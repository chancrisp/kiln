//! Explorer's Convert to menu for Kiln in the Microsoft Store package.
//!
//! A COM DLL that Windows 11's File Explorer asks for the right-click menu
//! of files (the package's manifest registers it, see
//! `packaging/msix/AppxManifest.xml`). Right-click, Convert to, a format:
//! it starts `kiln-app.exe --to=<format>` with every selected file. The
//! classic installer has its own menu (`packaging/convert-menu.wxs`) with
//! the same formats.
//!
//! The DLL runs inside Explorer's process tree, so it links nothing of
//! Kiln, holds no files open, writes no log, never waits, and lets no
//! panic out of a COM call. What it lists for each file type is a generated
//! table ([`formats`]); [`selection`] decides from paths alone, and `com`
//! is the Windows half.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod formats;
pub mod selection;

#[cfg(windows)]
mod com;

#[cfg(windows)]
pub use com::{ConvertCommand, DllCanUnloadNow, DllGetClassObject, Launcher, CLSID_CONVERT_TO};
