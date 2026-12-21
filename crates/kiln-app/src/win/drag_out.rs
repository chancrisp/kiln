//! Dragging held results out of Kiln, into Explorer, onto the desktop or
//! into another app. The shell builds the data object and runs the drag,
//! so the drag image, the cursor and every format a drop target expects
//! come from Windows.

use std::mem::ManuallyDrop;
use std::path::PathBuf;

use windows::core::{Error, Interface, Result, HSTRING};
use windows::Win32::Foundation::{GlobalFree, HWND};
use windows::Win32::System::Com::{
    CoTaskMemFree, IBindCtx, IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0,
    TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{IDropSource, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, IDataObjectAsyncCapability, IShellItemArray,
    SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName, CFSTR_PREFERREDDROPEFFECT,
};

/// Absolute PIDLs from `SHParseDisplayName`, each freed when this goes,
/// whichever way the drag went.
struct Pidls(Vec<*mut ITEMIDLIST>);

impl Drop for Pidls {
    fn drop(&mut self) {
        for &p in &self.0 {
            unsafe { CoTaskMemFree(Some(p as *const _)) };
        }
    }
}

/// Drag `files` out of the window, Move preferred and Copy allowed, and
/// return once the drag is over. The drop target finishes its work first:
/// asynchronous mode is off. Whether a file was moved is for the caller to
/// see, by whether it's still there: Explorer's own move reports no effect.
/// A drop and a cancelled drag are both `Ok`.
pub fn drag_files(hwnd: HWND, files: &[PathBuf]) -> Result<()> {
    transfer(hwnd, files, true, false)
}

/// Exported copies stay where the user saved them, even when the receiving
/// application defaults to moving files.
pub(super) fn copy_results(hwnd: HWND, files: &[PathBuf], clipboard: bool) -> Result<()> {
    transfer(hwnd, files, false, clipboard)
}

fn data_for(files: &[PathBuf], allow_move: bool) -> Result<IDataObject> {
    let mut pidls = Pidls(Vec::with_capacity(files.len()));
    for f in files {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let parsed = unsafe {
            SHParseDisplayName(
                &HSTRING::from(f.as_os_str()),
                None::<&IBindCtx>,
                &mut pidl,
                0,
                None,
            )
        };
        if !pidl.is_null() {
            pidls.0.push(pidl);
        }
        parsed?;
    }
    let refs: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|&p| p as *const _).collect();
    let items: IShellItemArray = unsafe { SHCreateShellItemArrayFromIDLists(&refs)? };
    let data: IDataObject = unsafe { items.BindToHandler(None::<&IBindCtx>, &BHID_DataObject)? };
    prefer(&data, allow_move)?;
    // Without the interface the data object is synchronous already.
    if let Ok(caps) = data.cast::<IDataObjectAsyncCapability>() {
        unsafe { caps.SetAsyncMode(false)? };
    }
    Ok(data)
}

fn transfer(hwnd: HWND, files: &[PathBuf], allow_move: bool, clipboard: bool) -> Result<()> {
    let data = data_for(files, allow_move)?;
    unsafe {
        if clipboard {
            use windows::Win32::System::Ole::{OleFlushClipboard, OleSetClipboard};
            OleSetClipboard(&data)?;
            return OleFlushClipboard();
        }
        SHDoDragDrop(
            Some(hwnd),
            &data,
            None::<&IDropSource>,
            if allow_move {
                DROPEFFECT_MOVE | DROPEFFECT_COPY
            } else {
                DROPEFFECT_COPY
            },
        )?
    };
    Ok(())
}

#[cfg(test)]
#[test]
fn a_workflow_offers_only_the_result_as_a_copy() {
    use windows::Win32::{
        System::Ole::{OleInitialize, OleUninitialize, ReleaseStgMedium, CF_HDROP},
        UI::Shell::{DragQueryFileW, HDROP},
    };
    let d = tempfile::tempdir().unwrap();
    let input = d.path().join("photo.png");
    std::fs::write(
        &input,
        include_bytes!("../../../../tests/fixtures/photo.png"),
    )
    .unwrap();
    let kiln = kiln_core::Kiln::new();
    let result = kiln.convert(&input, "jpg", &Default::default()).unwrap();
    let folder = d.path().join("Café & family");
    std::fs::create_dir(&folder).unwrap();
    let second = kiln
        .convert(
            &input,
            "jpg",
            &kiln_core::Options {
                out_dir: Some(folder),
                ..Default::default()
            },
        )
        .unwrap();
    let results = [result, second];
    // Read our own shell object in process. No clipboard or external target.
    unsafe {
        OleInitialize(None).unwrap();
        let data = data_for(&results, false).unwrap();
        let get = |kind| {
            data.GetData(&FORMATETC {
                cfFormat: kind,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            })
            .unwrap()
        };
        let mut drop = get(CF_HDROP.0);
        let handle = HDROP(drop.u.hGlobal.0);
        assert_eq!(DragQueryFileW(handle, u32::MAX, None), results.len() as u32);
        // The shell expands short (8.3) names in the temporary path.
        // Resolve both sides, including the original we must never offer.
        let original = input.canonicalize().unwrap();
        for (index, expected) in results.iter().enumerate() {
            let mut name = vec![0; 32768];
            let count = DragQueryFileW(handle, index as u32, Some(&mut name));
            let received = PathBuf::from(String::from_utf16_lossy(&name[..count as usize]));
            let received = received.canonicalize().unwrap();
            assert_eq!(received, expected.canonicalize().unwrap());
            assert_ne!(received, original);
        }
        ReleaseStgMedium(&mut drop);
        let mut pref = get(RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) as u16);
        let ptr = GlobalLock(pref.u.hGlobal) as *const u32;
        assert!(!ptr.is_null());
        assert_eq!(ptr.read_unaligned(), DROPEFFECT_COPY.0);
        let _ = GlobalUnlock(pref.u.hGlobal);
        ReleaseStgMedium(&mut pref);
        std::mem::drop(data);
        OleUninitialize();
    }
}

#[cfg(test)]
#[test]
#[ignore = "uses a real Windows Shell folder drop target"]
fn the_windows_folder_drop_target_copies_the_batch_without_moving_anything() {
    use windows::Win32::{
        Foundation::POINTL,
        System::{
            Ole::{IDropTarget, OleInitialize, OleUninitialize},
            SystemServices::{MK_CONTROL, MK_LBUTTON},
        },
        UI::Shell::{BHID_SFUIObject, IShellItem, SHCreateItemFromParsingName},
    };

    let d = tempfile::tempdir().unwrap();
    let receive = d.path().join("Received");
    std::fs::create_dir(&receive).unwrap();
    let original = include_bytes!("../../../../tests/fixtures/photo.png");
    let kiln = kiln_core::Kiln::new();
    let mut results = Vec::new();
    for name in ["Café", "Photo 2"] {
        let dir = d.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        let input = dir.join(format!("{name}.png"));
        std::fs::write(&input, original).unwrap();
        results.push(kiln.convert(&input, "jpg", &Default::default()).unwrap());
    }

    // Bind directly to this test's empty folder. No pointer movement,
    // system clipboard, active window or third-party application is involved.
    unsafe {
        OleInitialize(None).unwrap();
        {
            let folder: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(receive.as_os_str()), None).unwrap();
            let target: IDropTarget = folder
                .BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)
                .unwrap();
            let data = data_for(&results, false).unwrap();
            let mut effect = DROPEFFECT_COPY;
            let point = POINTL::default();
            target
                .DragEnter(&data, MK_LBUTTON | MK_CONTROL, point, &mut effect)
                .unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            target.Drop(&data, MK_CONTROL, point, &mut effect).unwrap();
        }
        OleUninitialize();
    }
    assert_eq!(std::fs::read_dir(&receive).unwrap().count(), results.len());
    for file in results {
        let copy = receive.join(file.file_name().unwrap());
        assert_eq!(std::fs::read(copy).unwrap(), std::fs::read(&file).unwrap());
        assert_eq!(std::fs::read(file.with_extension("png")).unwrap(), original);
    }
}

/// Tell drop targets which effect to prefer.
fn prefer(data: &IDataObject, allow_move: bool) -> Result<()> {
    let format = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if format == 0 {
        return Err(Error::from_thread());
    }
    let etc = FORMATETC {
        cfFormat: format as u16,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<u32>())?;
        let dst = GlobalLock(mem) as *mut u32;
        if dst.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err(Error::from_thread());
        }
        dst.write_unaligned(if allow_move {
            DROPEFFECT_MOVE.0
        } else {
            DROPEFFECT_COPY.0
        });
        let _ = GlobalUnlock(mem);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: mem },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        // With fRelease, the data object owns the memory once it's taken
        // it; until then it's still Kiln's to free.
        if let Err(e) = data.SetData(&etc, &medium, true) {
            let _ = GlobalFree(Some(mem));
            return Err(e);
        }
    }
    Ok(())
}
