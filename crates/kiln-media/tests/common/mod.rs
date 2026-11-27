//! Helpers shared by the test files that need Media Foundation.

/// True when CI has found no Media Foundation codecs on this machine and set
/// `KILN_CI_NO_MF=1`. The test then says so in the log and returns.
///
/// Without that variable nothing is skipped, so a PC that lacks Media
/// Foundation fails these tests loudly.
#[allow(dead_code)]
pub fn no_mf() -> bool {
    let off = std::env::var_os("KILN_CI_NO_MF").is_some_and(|v| v == "1");
    if off {
        eprintln!("skipped: no Media Foundation");
    }
    off
}

/// True on a CI runner (`CI`) whose Windows has no Dolby Digital (AC-3)
/// encoder, which its probe found (`KILN_CI_NO_AC3_ENC=1`) and Media
/// Foundation here confirms. Such a runner can neither write nor read AC3,
/// so a test that needs either says so in the log and returns.
///
/// Anywhere else this is false: a PC without the encoder fails these tests.
#[allow(dead_code)]
pub fn ci_lacks_ac3(test: &str) -> bool {
    let lacks = std::env::var_os("CI").is_some()
        && std::env::var_os("KILN_CI_NO_AC3_ENC").is_some_and(|v| v == "1")
        && !kiln_media::mf_codecs().ac3_enc;
    if lacks {
        eprintln!("{test}: skipped, this CI runner's Windows has no AC-3 encoder");
    }
    lacks
}
