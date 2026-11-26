//! Tests only: `kiln_core::inspect` given time.
//!
//! Each FFprobe run `inspect` starts is given 2 seconds, and on a machine
//! busy enough a cold start takes longer, so the read comes back without
//! the video's facts, as it should. A test that is about what Kiln does
//! with those facts reads the file again until they are there.

use std::path::Path;
use std::time::{Duration, Instant};

use kiln_core::{CancelToken, Facts, Kiln, Options};

/// How long a read that found no picture is tried again for. A build
/// linking beside the tests has kept FFprobe from answering within its 2
/// seconds five times in a row.
const PATIENCE: Duration = Duration::from_secs(60);

/// `inspect`'s facts for the video at `path`, read again while FFprobe ran
/// out of time before it saw the picture, for up to `PATIENCE`.
pub(crate) fn video_facts(
    kiln: &Kiln,
    path: &Path,
    opts: &Options,
    cancel: &CancelToken,
) -> Option<Facts> {
    let until = Instant::now() + PATIENCE;
    loop {
        let facts = kiln_core::inspect(kiln, path, opts, cancel);
        let seen = facts.as_ref().is_some_and(|f| f.picture.is_some());
        if seen || cancel.is_cancelled() || Instant::now() >= until {
            return facts;
        }
    }
}
