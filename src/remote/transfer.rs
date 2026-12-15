//! Transfer primitives for publishing a complete remote file without replacement.
//!
//! The caller runs this blocking interface on a worker. Implementations must
//! record the stage and intended target durably before creating either one.

use std::io::{self, Read};

const BUFFER_SIZE: usize = 256 * 1024;

/// Result of a no-replace publication attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Publication {
    Published,
    Conflict,
    /// The server may have performed the operation before the connection failed.
    Unconfirmed,
}

/// Operations supplied by an SFTP adapter for a single upload.
///
/// Paths and ownership are captured by the adapter. `prepare` must journal the
/// operation before it creates the stage and must use exclusive creation. A
/// failed prepare must retain enough journal state for subsequent recovery.
/// Cleanup after a failed prepare removes only stages whose ownership has been
/// confirmed, and reports any remaining or unconfirmed state.
pub trait UploadDestination {
    fn prepare(&mut self) -> io::Result<()>;
    /// Complete every write or return an error, including short writes.
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Verify staged length, flush if available, and close the remote file.
    fn finish(&mut self, expected_length: u64) -> io::Result<()>;
    /// Journal the attempt first, then publish with a no-replace primitive.
    /// Errors are reserved for failures known to have occurred before sending
    /// the publication request. Any unknown response after sending it must
    /// return `Unconfirmed`.
    fn publish(&mut self) -> io::Result<Publication>;
    /// Remove only confirmed, job-owned staging and update the recovery record.
    fn cleanup(&mut self) -> io::Result<()>;
}

/// The primary result and a separate cleanup warning when applicable.
#[derive(Debug)]
pub struct UploadResult {
    pub outcome: UploadOutcome,
    pub cleanup_warning: Option<io::Error>,
}

#[derive(Debug)]
pub enum UploadOutcome {
    Published { bytes: u64 },
    Conflict,
    Cancelled,
    Unconfirmed,
    Failed(io::Error),
}

/// Stream one already-opened and validated regular file to a remote stage.
///
/// `verify_source` rechecks the source identity and metadata after the read.
/// Progress counts bytes accepted by the adapter. Cancellation is honored
/// before publishing, while publication outcomes are always observed.
pub fn upload_file<R, D>(
    source: &mut R,
    destination: &mut D,
    expected_length: u64,
    mut cancelled: impl FnMut() -> bool,
    mut progress: impl FnMut(u64),
    verify_source: impl FnOnce(&R) -> io::Result<()>,
) -> UploadResult
where
    R: Read,
    D: UploadDestination,
{
    if cancelled() {
        return UploadResult {
            outcome: UploadOutcome::Cancelled,
            cleanup_warning: None,
        };
    }
    if let Err(error) = destination.prepare() {
        return UploadResult {
            outcome: UploadOutcome::Failed(error),
            cleanup_warning: destination.cleanup().err(),
        };
    }
    let mut buffer = vec![0; BUFFER_SIZE];
    let mut total = 0_u64;
    let copied = (|| -> io::Result<bool> {
        loop {
            if cancelled() {
                return Ok(false);
            }
            let count = match source.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count == 0 {
                break;
            }
            total = total
                .checked_add(count as u64)
                .ok_or_else(|| io::Error::other("source length overflow"))?;
            if total > expected_length {
                return Err(io::Error::other("source grew during transfer"));
            }
            destination.write_all(&buffer[..count])?;
            progress(total);
        }
        if total != expected_length {
            return Err(io::Error::other("source length changed during transfer"));
        }
        verify_source(source)?;
        destination.finish(total)?;
        Ok(!cancelled())
    })();
    let outcome = match copied {
        Ok(false) => UploadOutcome::Cancelled,
        Err(error) => UploadOutcome::Failed(error),
        Ok(true) => match destination.publish() {
            Ok(Publication::Published) => UploadOutcome::Published { bytes: total },
            Ok(Publication::Conflict) => UploadOutcome::Conflict,
            Ok(Publication::Unconfirmed) => UploadOutcome::Unconfirmed,
            Err(error) => UploadOutcome::Failed(error),
        },
    };
    // An unconfirmed publish can leave the final name pointing to this stage.
    // Leave the stage and recovery record for inspection in that case.
    let cleanup_warning = if matches!(outcome, UploadOutcome::Unconfirmed) {
        None
    } else {
        destination.cleanup().err()
    };
    UploadResult {
        outcome,
        cleanup_warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Destination {
        bytes: Vec<u8>,
        publication: Publication,
        cleaned: bool,
        finished: bool,
    }
    impl UploadDestination for Destination {
        fn prepare(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.bytes.extend_from_slice(bytes);
            Ok(())
        }
        fn finish(&mut self, size: u64) -> io::Result<()> {
            assert_eq!(self.bytes.len() as u64, size);
            self.finished = true;
            Ok(())
        }
        fn publish(&mut self) -> io::Result<Publication> {
            assert!(self.finished);
            Ok(self.publication)
        }
        fn cleanup(&mut self) -> io::Result<()> {
            self.cleaned = true;
            Ok(())
        }
    }
    fn destination(publication: Publication) -> Destination {
        Destination {
            bytes: Vec::new(),
            publication,
            cleaned: false,
            finished: false,
        }
    }
    #[test]
    fn streams_and_publishes_complete_file() {
        let mut source = Cursor::new(vec![7; BUFFER_SIZE + 17]);
        let mut destination = destination(Publication::Published);
        let mut progress = Vec::new();
        let result = upload_file(
            &mut source,
            &mut destination,
            (BUFFER_SIZE + 17) as u64,
            || false,
            |n| progress.push(n),
            |_| Ok(()),
        );
        assert!(matches!(result.outcome, UploadOutcome::Published { .. }));
        assert_eq!(destination.bytes.len(), BUFFER_SIZE + 17);
        assert_eq!(
            progress,
            vec![BUFFER_SIZE as u64, (BUFFER_SIZE + 17) as u64]
        );
        assert!(destination.cleaned);
    }
    #[test]
    fn failed_verification_prevents_publication() {
        let mut destination = destination(Publication::Published);
        let result = upload_file(
            &mut Cursor::new(b"data"),
            &mut destination,
            4,
            || false,
            |_| {},
            |_| Err(io::Error::other("changed")),
        );
        assert!(matches!(result.outcome, UploadOutcome::Failed(_)));
        assert!(!destination.finished);
        assert!(destination.cleaned);
    }
    #[test]
    fn unknown_publication_preserves_stage_for_recovery() {
        let mut destination = destination(Publication::Unconfirmed);
        let result = upload_file(
            &mut Cursor::new(b"data"),
            &mut destination,
            4,
            || false,
            |_| {},
            |_| Ok(()),
        );
        assert!(matches!(result.outcome, UploadOutcome::Unconfirmed));
        assert!(!destination.cleaned);
    }

    #[test]
    fn conflict_is_reported_and_stage_is_cleaned() {
        let mut destination = destination(Publication::Conflict);
        let result = upload_file(
            &mut Cursor::new(b"data"),
            &mut destination,
            4,
            || false,
            |_| {},
            |_| Ok(()),
        );
        assert!(matches!(result.outcome, UploadOutcome::Conflict));
        assert!(destination.cleaned);
    }

    #[test]
    fn cancellation_after_a_chunk_does_not_publish() {
        use std::cell::Cell;
        let mut destination = destination(Publication::Published);
        let cancel = Cell::new(false);
        let result = upload_file(
            &mut Cursor::new(vec![7; BUFFER_SIZE + 17]),
            &mut destination,
            (BUFFER_SIZE + 17) as u64,
            || cancel.get(),
            |_| cancel.set(true),
            |_| Ok(()),
        );
        assert!(matches!(result.outcome, UploadOutcome::Cancelled));
        assert!(!destination.finished);
        assert!(destination.cleaned);
    }

    #[test]
    fn interrupted_read_is_retried() {
        struct InterruptedOnce(bool);
        impl Read for InterruptedOnce {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.0 {
                    self.0 = true;
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let _ = buffer;
                Ok(0)
            }
        }
        let mut destination = destination(Publication::Published);
        let result = upload_file(
            &mut InterruptedOnce(false),
            &mut destination,
            0,
            || false,
            |_| {},
            |_| Ok(()),
        );
        assert!(matches!(
            result.outcome,
            UploadOutcome::Published { bytes: 0 }
        ));
    }

    #[test]
    fn preparation_failure_reports_cleanup_failure() {
        struct FailedPrepare;
        impl UploadDestination for FailedPrepare {
            fn prepare(&mut self) -> io::Result<()> {
                Err(io::Error::other("prepare"))
            }
            fn write_all(&mut self, _: &[u8]) -> io::Result<()> {
                unreachable!()
            }
            fn finish(&mut self, _: u64) -> io::Result<()> {
                unreachable!()
            }
            fn publish(&mut self) -> io::Result<Publication> {
                unreachable!()
            }
            fn cleanup(&mut self) -> io::Result<()> {
                Err(io::Error::other("cleanup"))
            }
        }
        let result = upload_file(
            &mut Cursor::new([]),
            &mut FailedPrepare,
            0,
            || false,
            |_| {},
            |_| Ok(()),
        );
        assert!(matches!(result.outcome, UploadOutcome::Failed(_)));
        assert_eq!(result.cleanup_warning.unwrap().to_string(), "cleanup");
    }
}
