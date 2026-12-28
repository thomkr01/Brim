//! The requests that are on their way. Every page gets two promises from [`crate::common::api`]:
//! - A press that comes twice sends one request: the second one waits for the answer of the first.
//! - An older read of an address never lands over a newer one: it gets the newer answer.
//!
//! Reads of different addresses (a filter, another item) do not know each other: `common::Newest`.
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::HashMap,
    future::Future,
    rc::Rc,
    task::{Poll, Waker},
};

type Answer = Result<Value, String>;

/// One request that changes something, and who else waits for its answer.
#[derive(Default)]
struct Sent {
    answer: Option<Answer>,
    waiting: Vec<Waker>,
}

/// The reads of one address that have no answer yet, and the newest answer that came.
#[derive(Default)]
struct Reads {
    last: u64,
    open: u32,
    newest: Option<(u64, Answer)>,
}

thread_local! {
    static SENT: RefCell<HashMap<String, Rc<RefCell<Sent>>>> = RefCell::default();
    static READS: RefCell<HashMap<String, Reads>> = RefCell::default();
}

/// Ends the request also when its future is dropped, so that nobody waits for ever.
struct Sending(String, Rc<RefCell<Sent>>);

impl Drop for Sending {
    fn drop(&mut self) {
        SENT.with_borrow_mut(|m| m.remove(&self.0));
        let mut sent = self.1.borrow_mut();
        sent.answer
            .get_or_insert_with(|| Err("The request was stopped. Try again.".into()));
        sent.waiting.drain(..).for_each(Waker::wake);
    }
}

/// Whether a POST to `path` only asks something. Its answer can change while an older one is still
/// on its way, so it is sent again.
pub fn asks(path: &str) -> bool {
    ["/check", "/preview", "/try"].iter().any(|end| path.ends_with(end))
}

/// Runs `send`, or waits for the same request (`key`) that is on its way.
pub async fn once(key: String, send: impl Future<Output = Answer>) -> Answer {
    if let Some(sent) = SENT.with_borrow(|m| m.get(&key).cloned()) {
        return std::future::poll_fn(move |cx| {
            let mut sent = sent.borrow_mut();
            match &sent.answer {
                Some(a) => Poll::Ready(a.clone()),
                None => {
                    sent.waiting.push(cx.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await;
    }
    let sending = Sending(key.clone(), Rc::default());
    SENT.with_borrow_mut(|m| m.insert(key, sending.1.clone()));
    let answer = send.await;
    sending.1.borrow_mut().answer = Some(answer.clone());
    answer
}

/// Runs `read` of `path`. When a newer read of it was answered first, that answer is returned.
pub async fn newest(path: &str, read: impl Future<Output = Answer>) -> Answer {
    let n = READS.with_borrow_mut(|m| {
        let r = m.entry(path.to_string()).or_default();
        r.last += 1;
        r.open += 1;
        r.last
    });
    let answer = read.await;
    READS.with_borrow_mut(|m| {
        let Some(r) = m.get_mut(path) else {
            return answer;
        };
        r.open -= 1;
        if r.open == 0 {
            let last = m.remove(path).and_then(|r| r.newest);
            return last.filter(|(at, _)| *at > n).map_or(answer, |(_, a)| a);
        }
        match &r.newest {
            Some((at, a)) if *at > n => a.clone(),
            _ => {
                // A failed read is no answer to show in place of an older good one.
                if answer.is_ok() {
                    r.newest = Some((n, answer.clone()));
                }
                answer
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{cell::Cell, pin::pin, task::Context};

    /// A request whose answer the test gives.
    fn waits(on: &Rc<Cell<Option<Answer>>>, sent: &Rc<Cell<u32>>) -> impl Future<Output = Answer> {
        let (on, sent) = (on.clone(), sent.clone());
        let mut first = true;
        std::future::poll_fn(move |_| {
            if std::mem::take(&mut first) {
                sent.set(sent.get() + 1);
            }
            on.take().map_or(Poll::Pending, Poll::Ready)
        })
    }

    #[test]
    fn a_double_press_sends_one_request() {
        let (on, sent) = (Rc::default(), Rc::default());
        let mut cx = Context::from_waker(Waker::noop());
        let mut a = pin!(once("POST /x {}".into(), waits(&on, &sent)));
        assert!(a.as_mut().poll(&mut cx).is_pending());
        let mut b = pin!(once("POST /x {}".into(), waits(&on, &sent)));
        assert!(b.as_mut().poll(&mut cx).is_pending());
        // Another body is another request.
        let mut c = pin!(once("POST /x {1}".into(), waits(&Rc::default(), &sent)));
        assert!(c.as_mut().poll(&mut cx).is_pending());
        assert_eq!(sent.get(), 2);
        on.set(Some(Ok(json!(1))));
        assert_eq!(a.as_mut().poll(&mut cx), Poll::Ready(Ok(json!(1))));
        assert_eq!(b.as_mut().poll(&mut cx), Poll::Ready(Ok(json!(1))));
        // A press after the answer is a new one.
        let mut d = pin!(once("POST /x {}".into(), waits(&on, &sent)));
        assert!(d.as_mut().poll(&mut cx).is_pending());
        assert_eq!(sent.get(), 3);
    }

    #[test]
    fn a_question_is_no_action() {
        assert!(asks("/api/guilds/1/wizard/auto-setup/check"));
        assert!(!asks("/api/guilds/1/embeds/2/delete"));
    }

    #[test]
    fn a_dropped_request_lets_the_others_go() {
        let sent = Rc::default();
        let mut cx = Context::from_waker(Waker::noop());
        let mut a = Box::pin(once("POST /y {}".into(), waits(&Rc::default(), &sent)));
        assert!(a.as_mut().poll(&mut cx).is_pending());
        let mut b = pin!(once("POST /y {}".into(), waits(&Rc::default(), &sent)));
        assert!(b.as_mut().poll(&mut cx).is_pending());
        drop(a);
        assert!(matches!(b.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
    }

    #[test]
    fn an_older_read_gets_the_newer_answer() {
        let (old, new, sent) = (Rc::default(), Rc::default(), Rc::default());
        let mut cx = Context::from_waker(Waker::noop());
        let mut a = pin!(newest("/z", waits(&old, &sent)));
        assert!(a.as_mut().poll(&mut cx).is_pending());
        let mut b = pin!(newest("/z", waits(&new, &sent)));
        assert!(b.as_mut().poll(&mut cx).is_pending());
        new.set(Some(Ok(json!("new"))));
        assert_eq!(b.as_mut().poll(&mut cx), Poll::Ready(Ok(json!("new"))));
        old.set(Some(Ok(json!("old"))));
        assert_eq!(a.as_mut().poll(&mut cx), Poll::Ready(Ok(json!("new"))));
        assert!(READS.with_borrow(HashMap::is_empty));
    }

    #[test]
    fn a_failed_newer_read_leaves_the_older_answer() {
        let (old, new, sent) = (Rc::default(), Rc::default(), Rc::default());
        let mut cx = Context::from_waker(Waker::noop());
        let mut a = pin!(newest("/w", waits(&old, &sent)));
        assert!(a.as_mut().poll(&mut cx).is_pending());
        let mut b = pin!(newest("/w", waits(&new, &sent)));
        assert!(b.as_mut().poll(&mut cx).is_pending());
        new.set(Some(Err("no".into())));
        assert_eq!(b.as_mut().poll(&mut cx), Poll::Ready(Err("no".into())));
        old.set(Some(Ok(json!("old"))));
        assert_eq!(a.as_mut().poll(&mut cx), Poll::Ready(Ok(json!("old"))));
    }
}
