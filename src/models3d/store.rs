//! Searching the providers in the background and remembering what they answered.

use super::{providers, Error, Model, Provider, Query};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// What is known about the model of a query.
#[derive(Clone)]
pub enum State {
    Loading,
    Ready { model: Arc<Model>, provider: &'static str },
    /// No provider has it.
    Missing,
    /// The search failed and can be retried.
    Failed(String),
}

type Wake = Box<dyn Fn() + Send>;

struct Worker {
    jobs: Sender<Query>,
    done: Receiver<(Query, State)>,
}

/// The models of this session, one entry per [`Query`].
#[derive(Default)]
pub struct Store {
    states: HashMap<Query, State>,
    worker: Option<Worker>,
}

/// Ask each provider in turn; the first model wins.
pub fn search(providers: &[Box<dyn Provider>], query: &Query) -> State {
    let mut failure = None;
    for p in providers {
        match p.find(query) {
            Ok(m) => return State::Ready { model: Arc::new(m), provider: p.name() },
            Err(Error::NotFound) => {}
            Err(Error::Unavailable(e)) => {
                failure.get_or_insert(format!("{}: {}", p.name(), e));
            }
        }
    }
    failure.map_or(State::Missing, State::Failed)
}

impl Store {
    /// The state of a query, starting the search the first time. `wake` is called when an
    /// answer arrives (to redraw the window).
    pub fn get(&mut self, query: &Query, wake: impl Fn() -> Wake) -> State {
        if let Some(s) = self.states.get(query) {
            return s.clone();
        }
        let worker = self.worker.get_or_insert_with(|| {
            let (jobs, todo) = channel::<Query>();
            let (answer, done) = channel();
            let wake = wake();
            std::thread::spawn(move || {
                let providers = providers::all();
                for q in todo {
                    // A bug in one reader must not stop the following searches.
                    let state = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| search(&providers, &q)))
                        .unwrap_or_else(|_| State::Failed("a model couldn't be read".into()));
                    if answer.send((q, state)).is_err() {
                        break;
                    }
                    wake();
                }
            });
            Worker { jobs, done }
        });
        let state = match worker.jobs.send(query.clone()) {
            Ok(()) => State::Loading,
            Err(_) => State::Failed("the model search stopped".into()),
        };
        self.states.insert(query.clone(), state.clone());
        state
    }

    /// Take in the answers that arrived.
    pub fn poll(&mut self) {
        if let Some(w) = &self.worker {
            self.states.extend(w.done.try_iter());
        }
    }

    /// What is known about a query, without starting a search.
    pub fn peek(&self, query: &Query) -> Option<&State> {
        self.states.get(query)
    }

    /// Forget every answer, so that the files are read again (a model was added or changed).
    pub fn reload(&mut self) {
        self.states.clear();
    }

    pub fn loading(&self) -> usize {
        self.states.values().filter(|s| matches!(s, State::Loading)).count()
    }

    /// The first failure, if any search failed.
    pub fn failure(&self) -> Option<&str> {
        self.states.values().find_map(|s| match s {
            State::Failed(e) => Some(e.as_str()),
            _ => None,
        })
    }

    /// Forget the failed searches, so that they run again.
    pub fn retry(&mut self) {
        self.states.retain(|_, s| !matches!(s, State::Failed(_)));
    }
}
