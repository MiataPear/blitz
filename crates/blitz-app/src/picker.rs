//! The system's file picker, open beside the browser rather than blocking it.

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use winit::window::Window;

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn wait_for<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => thread::park(),
        }
    }
}

/// Ask for files. `done` runs on another thread, with nothing when the picker was cancelled.
pub fn pick_files(window: &Window, done: impl FnOnce(Vec<PathBuf>) + Send + 'static) {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Attach files")
        .set_parent(window);
    // macOS only allows creating the picker here, on the window's thread.
    let picked = Box::pin(dialog.pick_files());
    thread::spawn(move || {
        let files = wait_for(picked).unwrap_or_default();
        done(files.iter().map(|file| file.path().to_path_buf()).collect());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_an_answer_from_another_thread() {
        let mut polled = false;
        let answer = std::future::poll_fn(move |context| {
            if polled {
                return Poll::Ready(7);
            }
            polled = true;
            let waker = context.waker().clone();
            thread::spawn(move || waker.wake());
            Poll::Pending
        });
        assert_eq!(wait_for(answer), 7);
    }
}
