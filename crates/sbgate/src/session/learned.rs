//! The names the command line completes that the engine alone knows: asked for
//! once, and kept until a command has run
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What was not told is asked for again no sooner
const AGAIN: Duration = Duration::from_secs(30);

struct Kept<K, V> {
    had: HashMap<K, V>,
    /// Beside, and when
    asked: HashMap<K, Instant>,
    /// How many times it was forgotten: what was asked before is old by then
    turn: u64,
}

type Ask<K, V> = Box<dyn Fn(&K) -> Option<V> + Send + Sync>;

pub struct Learned<K, V> {
    kept: Mutex<Kept<K, V>>,
    ask: Ask<K, V>,
}

impl<K, V> Learned<K, V>
where
    K: Clone + Eq + Hash + Send + 'static,
    V: Clone + Default + Send + 'static,
{
    /// `ask`: None where it is not told
    pub fn new(ask: impl Fn(&K) -> Option<V> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            kept: Mutex::new(Kept {
                had: HashMap::new(),
                asked: HashMap::new(),
                turn: 0,
            }),
            ask: Box::new(ask),
        })
    }

    fn kept(&self) -> MutexGuard<'_, Kept<K, V>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits for the engine: for who asked for it, with Tab
    pub fn wait(&self, of: &K) -> V {
        if let Some(had) = self.kept().had.get(of) {
            return had.clone();
        }
        let told = (self.ask)(of);
        if let Some(told) = &told {
            self.kept().had.insert(of.clone(), told.clone());
        }
        told.unwrap_or_default()
    }

    /// What is known by now: the keys never wait. It is asked for beside, and
    /// is there a while later
    pub fn peek(self: &Arc<Self>, of: &K) -> V {
        let mut kept = self.kept();
        if let Some(had) = kept.had.get(of) {
            return had.clone();
        }
        if kept.asked.get(of).is_none_or(|at| at.elapsed() > AGAIN) {
            kept.asked.insert(of.clone(), Instant::now());
            let (this, of, turn) = (self.clone(), of.clone(), kept.turn);
            std::thread::spawn(move || {
                let told = (this.ask)(&of);
                let mut kept = this.kept();
                if let Some(told) = told.filter(|_| kept.turn == turn) {
                    kept.had.insert(of, told);
                }
            });
        }
        V::default()
    }

    pub fn forget(&self) {
        let mut kept = self.kept();
        kept.had.clear();
        kept.asked.clear();
        kept.turn += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn never_waits_while_one_types() {
        let (answer, told) = mpsc::channel::<Option<u8>>();
        let (tell, asked) = mpsc::channel();
        let told = Mutex::new(told);
        let names = Learned::new(move |_: &()| {
            tell.send(()).unwrap();
            told.lock().unwrap().recv().unwrap()
        });
        let until = |is: u8| {
            let begun = Instant::now();
            while names.peek(&()) != is {
                assert!(begun.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        /* Asked once, however many keys come */
        for _ in 0..5 {
            assert_eq!(names.peek(&()), 0);
        }
        asked.recv().unwrap();
        assert!(asked.try_recv().is_err());
        answer.send(Some(7)).unwrap();
        until(7);
        assert_eq!(names.wait(&()), 7);
        /* What was asked before a command ran is not taken after it */
        names.forget();
        assert_eq!(names.peek(&()), 0);
        asked.recv().unwrap();
        names.forget();
        assert_eq!(names.peek(&()), 0);
        asked.recv().unwrap();
        answer.send(Some(8)).unwrap();
        answer.send(Some(9)).unwrap();
        let begun = Instant::now();
        while names.peek(&()) == 0 {
            assert!(begun.elapsed() < Duration::from_secs(10));
        }
        /* Not told: nothing is kept, and Tab asks anew */
        names.forget();
        answer.send(None).unwrap();
        assert_eq!(names.wait(&()), 0);
        answer.send(Some(3)).unwrap();
        assert_eq!(names.wait(&()), 3);
    }
}
