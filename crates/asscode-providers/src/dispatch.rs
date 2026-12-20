//! Claim one generation in an existing private, durable per-turn directory.
//! The dispatcher owns this directory. Attempts and restarts must reuse it.
//! Never let tool sandboxes write here. A claim is permanent even after an error.
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub fn dispatch_once<T>(turn: &Path, send: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let mut marker = OpenOptions::new().write(true).create_new(true).mode(0o600).open(turn.join("generation.claim"))?;
    marker.write_all(b"reserved before dispatch\n")?;
    marker.sync_all()?;
    File::open(turn)?.sync_all()?;
    send()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn one_sender_even_after_timeout_and_restart() {
        let td = tempfile::tempdir().unwrap();
        let turn = td.path();
        let count = AtomicUsize::new(0);
        thread::scope(|s| {
            let jobs: Vec<_> = (0..12)
                .map(|_| {
                    s.spawn(|| {
                        dispatch_once(turn, || {
                            count.fetch_add(1, Ordering::SeqCst);
                            Err::<(), _>(io::Error::from(io::ErrorKind::TimedOut))
                        })
                        .unwrap_err()
                        .kind()
                    })
                })
                .collect();
            let mut denied = 0;
            for job in jobs {
                match job.join().unwrap() {
                    io::ErrorKind::AlreadyExists => denied += 1,
                    io::ErrorKind::TimedOut => (),
                    e => panic!("unexpected error {e:?}"),
                }
            }
            assert_eq!(denied, 11);
        });
        let from_disk = turn.to_owned();
        let retry: io::Result<()> = dispatch_once(&from_disk, || panic!("duplicate dispatch"));
        assert_eq!(retry.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
}
