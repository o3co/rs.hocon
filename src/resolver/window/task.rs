//! Recursion on an explicit stack.
//!
//! The resolver's recursion (a substitution's lookup resolves the slots on
//! its path, whose entries hold substitutions, …) nests as deep as the
//! document's chains of substitutions: a chain of N `+=` lines nests N
//! look-backs. Written as futures and driven by [`Exec::run`], it never
//! exhausts the thread's stack, however long the chain: each nested call is
//! a boxed future on a heap-allocated stack, and the driver polls only the
//! top one, so every poll starts from the same host frame.
//!
//! The lazy objects a resolve builds nest as deep too (an object
//! concatenated onto its own field, N times, is N wrappers deep); their
//! accessors compute the wrapped objects' answers first, from a work list
//! ([`super::objects`]), and are dropped from one, so they do not recurse per
//! level either. What still recurses on the host stack is a walk over one
//! value's own nesting (converting a result, dropping it). The parser bounds
//! two of its sources: a document is at most `MAX_DOCUMENT_DEPTH` levels deep,
//! and a key may build on its own value in a nesting form at most
//! `MAX_SELF_REF_CHAIN_DEPTH` times, as far as [`super::doc::ChainGuard`]
//! counts them. Nothing bounds the rest, such as a chain of different keys
//! that each nest the one before (`a1 = [${a0}]`, `a2 = [${a1}]`, …): the
//! resolution model sets no limit for it (rs#245).
//!
//! A caller `.await`s [`Exec::call`] at once: the call pushes the callee, the
//! caller returns `Pending`, the driver runs the callee to completion, and
//! the caller's next poll takes the callee's result. Nothing here is
//! asynchronous: there is no waker and no I/O.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

type Job = Pin<Box<dyn Future<Output = ()>>>;

/// The explicit stack of suspended calls.
#[derive(Default)]
pub(crate) struct Exec {
    stack: RefCell<Vec<Job>>,
}

/// The result of a call, once the callee has finished.
pub(crate) struct Call<T> {
    out: Rc<RefCell<Option<T>>>,
}

impl<T> Future for Call<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<T> {
        match self.out.borrow_mut().take() {
            Some(v) => Poll::Ready(v),
            None => Poll::Pending,
        }
    }
}

impl Exec {
    /// Push `fut` to run next; await the result at once.
    pub(crate) fn call<T: 'static>(&self, fut: impl Future<Output = T> + 'static) -> Call<T> {
        let out = Rc::new(RefCell::new(None));
        let slot = out.clone();
        self.stack.borrow_mut().push(Box::pin(async move {
            let v = fut.await;
            *slot.borrow_mut() = Some(v);
        }));
        Call { out }
    }

    /// Run `fut`, and every call it makes, to completion.
    pub(crate) fn run<T: 'static>(&self, fut: impl Future<Output = T> + 'static) -> T {
        // Drops whatever is left on the stack, also when a poll panics: the
        // jobs hold the resolver, which holds this stack.
        struct Clear<'a>(&'a Exec);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                let jobs = std::mem::take(&mut *self.0.stack.borrow_mut());
                drop(jobs);
            }
        }
        let _clear = Clear(self);
        let done = self.call(fut);
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        loop {
            let job = self.stack.borrow_mut().pop();
            let Some(mut job) = job else {
                break;
            };
            let below = self.stack.borrow().len();
            if job.as_mut().poll(&mut cx).is_pending() {
                // It made a call: it waits under its callee.
                let mut stack = self.stack.borrow_mut();
                assert!(stack.len() > below, "a resolver step waits on nothing");
                stack.insert(below, job);
            }
        }
        let out = done.out.borrow_mut().take();
        out.expect("the resolve finished")
    }
}

fn noop_waker() -> Waker {
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let raw = RawWaker::new(std::ptr::null(), &VTABLE);
    // A waker whose functions do nothing: nothing is ever woken.
    #[allow(unsafe_code)]
    unsafe {
        Waker::from_raw(raw)
    }
}
