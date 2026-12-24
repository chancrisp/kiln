//! The menu object, made directly and given real shell item arrays built
//! from temp files. Nothing starts Kiln: the launcher is a recorder.

use super::*;
use std::fs;
use tempfile::TempDir;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHCreateShellItemArrayFromIDLists};

const EXE: &str = r"C:\Kiln Package\kiln-app.exe";

/// What the launcher was asked to run: each command line.
#[derive(Clone, Default)]
struct Recorder(Rc<RefCell<Vec<String>>>);

impl Launcher for Recorder {
    fn launch(&self, exe: &Path, line: &[u16]) -> Result<()> {
        assert_eq!(exe, Path::new(EXE));
        self.0
            .borrow_mut()
            .push(String::from_utf16(line).expect("a line of text"));
        Ok(())
    }
}

fn command() -> (IExplorerCommand, Recorder) {
    // Explorer's threads are apartments; so are the tests'.
    // SAFETY: plain COM initialisation of this thread; already done is fine.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let recorder = Recorder::default();
    (
        ConvertCommand::make(PathBuf::from(EXE), Box::new(recorder.clone())),
        recorder,
    )
}

/// A folder with one file per name (a name ending in `/` is a folder), and
/// the shell's array of them in the order given.
fn selection(names: &[&str]) -> (TempDir, IShellItemArray, Vec<PathBuf>) {
    let dir = tempfile::tempdir().expect("a temp folder");
    // The shell names items by their long path, and TEMP can be a short
    // one (GitHub's runners have `C:\Users\RUNNER~1\...`), so the paths
    // the tests expect are the long ones too.
    let long = fs::canonicalize(dir.path()).expect("the temp folder's long path");
    let long = long
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .map_or(long.clone(), PathBuf::from);
    let mut paths = Vec::new();
    for name in names {
        let path = long.join(name.trim_end_matches('/'));
        if name.ends_with('/') {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, b"x").unwrap();
        }
        paths.push(path);
    }
    let ids: Vec<*mut ITEMIDLIST> = paths
        .iter()
        .map(|p| {
            let w = nul_ended(p.as_os_str());
            // SAFETY: `w` ends in NUL.
            let id = unsafe { ILCreateFromPathW(PCWSTR(w.as_ptr())) };
            assert!(!id.is_null(), "no shell item for {}", p.display());
            id
        })
        .collect();
    let list: Vec<*const ITEMIDLIST> = ids.iter().map(|i| *i as *const _).collect();
    // SAFETY: the lists are valid until freed just below.
    let array = unsafe { SHCreateShellItemArrayFromIDLists(&list) }.expect("an array");
    for id in ids {
        // SAFETY: made by ILCreateFromPathW above, freed once.
        unsafe { ILFree(Some(id)) };
    }
    (dir, array, paths)
}

fn string_of(p: PWSTR) -> String {
    // SAFETY: a NUL-ended string from the command, in COM memory.
    unsafe {
        let s = p.to_string().unwrap();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

fn hidden(c: &IExplorerCommand, a: &IShellItemArray) -> bool {
    // SAFETY: a plain call on a live command.
    let state = unsafe { c.GetState(a, false) }.expect("a state");
    assert!(state == ECS_ENABLED.0 as u32 || state == ECS_HIDDEN.0 as u32);
    state == ECS_HIDDEN.0 as u32
}

/// The titles Explorer would show in the submenu: every place that isn't
/// hidden, walked the way Explorer walks them.
fn submenu(parent: &IExplorerCommand, a: &IShellItemArray) -> Vec<String> {
    let (_, shown) = places(parent, a);
    shown.into_iter().map(|(title, _)| title).collect()
}

/// The shown places' titles with the commands, and how many places there are.
fn places(
    parent: &IExplorerCommand,
    a: &IShellItemArray,
) -> (usize, Vec<(String, IExplorerCommand)>) {
    // SAFETY: plain calls on live objects; Next gets room for 16.
    unsafe {
        let all = parent.EnumSubCommands().expect("subcommands");
        let mut got: [Option<IExplorerCommand>; 16] = Default::default();
        let mut fetched = 0u32;
        let hr = all.Next(&mut got, Some(&mut fetched));
        assert_eq!(hr, S_FALSE, "fewer places than asked for");
        let mut shown = Vec::new();
        for c in got.iter().take(fetched as usize).flatten() {
            if !hidden(c, a) {
                shown.push((string_of(c.GetTitle(a).unwrap()), c.clone()));
            }
        }
        (fetched as usize, shown)
    }
}

fn titles(formats: &[&str]) -> Vec<String> {
    let mut entries: Vec<_> = formats.iter().map(|f| f.to_ascii_uppercase()).collect();
    entries.push("Workflows…".into());
    entries
}

#[test]
fn the_parent_is_convert_to_with_kilns_icon_and_a_submenu() {
    let (c, _) = command();
    // SAFETY: plain calls on a live command.
    unsafe {
        assert_eq!(
            string_of(c.GetTitle(None::<&IShellItemArray>).unwrap()),
            "Convert to"
        );
        assert_eq!(
            string_of(c.GetIcon(None::<&IShellItemArray>).unwrap()),
            format!("{EXE},0")
        );
        assert_eq!(c.GetFlags().unwrap(), ECF_HASSUBCOMMANDS.0 as u32);
        // No tooltip, no name: no words but the menu's own.
        assert!(c.GetToolTip(None::<&IShellItemArray>).is_err());
        assert!(c.GetCanonicalName().is_err());
    }
}

#[test]
fn a_photo_shows_the_menu_and_its_formats_in_the_classic_menus_order() {
    let (c, _) = command();
    let (_dir, a, _) = selection(&["photo.png"]);
    assert!(!hidden(&c, &a));
    assert_eq!(
        submenu(&c, &a),
        titles(&["jpg", "webp", "pdf", "avif", "gif", "tiff"])
    );
}

#[test]
fn the_places_are_as_many_as_the_longest_list_and_the_extras_are_hidden() {
    let (c, _) = command();
    let (_dir, a, _) = selection(&["photo.png"]);
    let (count, shown) = places(&c, &a);
    assert_eq!(count, MOST_FORMATS);
    assert!(shown.len() < count);
}

#[test]
fn files_of_a_type_kiln_doesnt_read_hide_the_menu() {
    let (c, _) = command();
    let (_d, zip, _) = selection(&["a.zip"]);
    assert!(hidden(&c, &zip));
    assert!(submenu(&c, &zip).is_empty());
    let (_d, none, _) = selection(&["noextension"]);
    assert!(hidden(&c, &none));
    // One of them in a mixed selection hides it for all.
    let (_d, mixed, _) = selection(&["a.png", "b.zip"]);
    assert!(hidden(&c, &mixed));
}

#[test]
fn a_folder_isnt_a_file_even_when_named_like_one() {
    let (c, _) = command();
    let (_d, only, _) = selection(&["pictures.png/"]);
    assert!(hidden(&c, &only));
    // Beside a real photo it is left out, and the photo's menu stands.
    let (_d, both, _) = selection(&["pictures.png/", "photo.png"]);
    assert!(!hidden(&c, &both));
    assert_eq!(
        submenu(&c, &both),
        titles(&["jpg", "webp", "pdf", "avif", "gif", "tiff"])
    );
}

#[test]
fn mixed_types_get_the_formats_every_file_can_become_in_the_first_files_order() {
    let (c, _) = command();
    let png = crate::selection::formats_for("png").unwrap();
    let jpg = crate::selection::formats_for("jpg").unwrap();
    let want = |first: &[&'static str], second: &[&str]| -> Vec<String> {
        titles(
            &first
                .iter()
                .copied()
                .filter(|f| second.contains(f))
                .collect::<Vec<_>>(),
        )
    };
    let (_d, a, _) = selection(&["a.png", "b.jpg"]);
    assert_eq!(submenu(&c, &a), want(png, jpg));
    let (_d, b, _) = selection(&["b.jpg", "a.png"]);
    assert_eq!(submenu(&c, &b), want(jpg, png));
    assert!(!submenu(&c, &a).is_empty());
}

#[test]
fn a_new_selection_is_never_answered_from_the_last_one() {
    let (c, _) = command();
    let (_d1, photo, _) = selection(&["photo.png"]);
    let (_d2, zip, _) = selection(&["a.zip"]);
    for _ in 0..3 {
        assert!(!hidden(&c, &photo));
        assert!(hidden(&c, &zip));
        assert_eq!(submenu(&c, &photo).len(), 7);
        assert!(submenu(&c, &zip).is_empty());
    }
}

#[test]
fn no_selection_at_all_is_a_hidden_menu_not_an_error() {
    let (c, _) = command();
    // SAFETY: plain calls on a live command.
    unsafe {
        assert_eq!(
            c.GetState(None::<&IShellItemArray>, false).unwrap(),
            ECS_HIDDEN.0 as u32
        );
        let (_, subs) = (0, c.EnumSubCommands().unwrap());
        let mut one: [Option<IExplorerCommand>; 1] = Default::default();
        assert_eq!(subs.Next(&mut one, None), S_OK);
        let sub = one[0].take().unwrap();
        assert_eq!(
            sub.GetState(None::<&IShellItemArray>, false).unwrap(),
            ECS_HIDDEN.0 as u32
        );
        assert!(sub.GetTitle(None::<&IShellItemArray>).is_err());
        assert!(sub.Invoke(None::<&IShellItemArray>, None).is_err());
    }
}

#[test]
fn mixed_supported_files_can_open_workflows_without_a_common_target() {
    let (c, _) = command();
    let (_d, mixed, _) = selection(&["one.jpg", "two.mp4", "three.pdf"]);
    assert_eq!(submenu(&c, &mixed), ["Workflows…"]);
}

#[test]
fn workflows_opens_the_chooser_with_every_selected_file() {
    let (c, run) = command();
    let (_d, a, paths) = selection(&["one.png", "two.png"]);
    let (_, shown) = places(&c, &a);
    let (label, button) = shown.last().unwrap();
    assert_eq!(label, "Workflows…");
    unsafe { button.Invoke(&a, None) }.unwrap();
    let lines = run.0.borrow();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("--to=workflows"));
    for p in paths {
        assert!(lines[0]
            .to_lowercase()
            .contains(&p.to_string_lossy().to_lowercase()));
    }
}

#[test]
fn picking_a_format_runs_kiln_with_it_and_every_selected_file() {
    let (c, run) = command();
    let (_d, a, paths) = selection(&["one.png", "two.png", "three.png", "four.png"]);
    let (_, shown) = places(&c, &a);
    let (title, webp) = &shown[1];
    assert_eq!(title, "WEBP");
    // SAFETY: a plain call on a live command.
    unsafe { webp.Invoke(&a, None) }.expect("invoked");
    let quoted: Vec<String> = paths
        .iter()
        .map(|p| format!("\"{}\"", p.display()))
        .collect();
    assert_eq!(
        run.0
            .borrow()
            .iter()
            .map(|l| l.to_lowercase())
            .collect::<Vec<_>>(),
        [format!("\"{EXE}\" --to=webp {}", quoted.join(" ")).to_lowercase()]
    );
}

#[test]
fn a_big_selection_is_one_launch_with_no_file_cap() {
    let (c, run) = command();
    let names: Vec<String> = (0..60).map(|i| format!("img{i:02}.jpg")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_d, a, _) = selection(&refs);
    let (_, shown) = places(&c, &a);
    // SAFETY: a plain call on a live command.
    unsafe { shown[0].1.Invoke(&a, None) }.unwrap();
    let lines = run.0.borrow();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("--to=png"));
    assert_eq!(lines[0].matches(".jpg\"").count(), 60);
}

#[test]
fn folders_in_the_selection_are_not_passed_to_kiln() {
    let (c, run) = command();
    let (_d, a, paths) = selection(&["a folder/", "photo.png"]);
    let (_, shown) = places(&c, &a);
    // SAFETY: a plain call on a live command.
    unsafe { shown[0].1.Invoke(&a, None) }.unwrap();
    let lines = run.0.borrow();
    assert_eq!(lines.len(), 1);
    assert!(lines[0]
        .to_lowercase()
        .ends_with(&format!("\"{}\"", paths[1].display()).to_lowercase()));
    assert!(!lines[0].contains("a folder"));
}

#[test]
fn a_place_with_no_format_for_the_selection_runs_nothing() {
    let (c, run) = command();
    let (_d, a, _) = selection(&["photo.png"]);
    let (_, all) = {
        // SAFETY: plain calls on live objects.
        unsafe {
            let subs = c.EnumSubCommands().unwrap();
            let mut got: [Option<IExplorerCommand>; 16] = Default::default();
            let _ = subs.Next(&mut got, None);
            (0, got)
        }
    };
    let last = all[MOST_FORMATS - 1].as_ref().unwrap();
    // SAFETY: a plain call on a live command.
    assert!(unsafe { last.Invoke(&a, None) }.is_err());
    assert!(run.0.borrow().is_empty());
}

#[test]
fn the_enumerator_walks_skips_resets_and_clones() {
    let (c, _) = command();
    // SAFETY: plain calls on live objects.
    unsafe {
        let all = c.EnumSubCommands().unwrap();
        let mut one: [Option<IExplorerCommand>; 1] = Default::default();
        assert_eq!(all.Next(&mut one, None), S_OK);
        all.Skip(2).unwrap();
        let copy = all.Clone().unwrap();
        let mut rest: [Option<IExplorerCommand>; 16] = Default::default();
        let mut n = 0u32;
        assert_eq!(all.Next(&mut rest, Some(&mut n)), S_FALSE);
        assert_eq!(n as usize, MOST_FORMATS - 3);
        let mut again: [Option<IExplorerCommand>; 16] = Default::default();
        let mut m = 0u32;
        let _ = copy.Next(&mut again, Some(&mut m));
        assert_eq!(m, n, "a clone keeps the place it was cloned at");
        all.Reset().unwrap();
        let mut m = 0u32;
        let mut fresh: [Option<IExplorerCommand>; 16] = Default::default();
        let _ = all.Next(&mut fresh, Some(&mut m));
        assert_eq!(m as usize, MOST_FORMATS);
        // Skipping past the end (S_FALSE, which the wrapper calls success)
        // leaves nothing to fetch.
        let _ = all.Skip(100);
        let mut none = 9u32;
        assert_eq!(all.Next(&mut one, Some(&mut none)), S_FALSE);
        assert_eq!(none, 0);
    }
}

#[test]
fn a_panic_inside_a_call_is_an_error_not_an_unwind() {
    let err = guard::<()>(|| panic!("a bug")).unwrap_err();
    assert_eq!(err.code(), E_FAIL);
    assert_eq!(guard_hr(|| panic!("a bug")), E_FAIL);
}

#[test]
fn com_gets_a_factory_for_the_class_and_a_command_from_it() {
    // SAFETY: plain COM calls; the out pointers are to locals.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut raw: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            DllGetClassObject(&CLSID_CONVERT_TO, &IClassFactory::IID, &mut raw),
            S_OK
        );
        let factory = IClassFactory::from_raw(raw);
        let held: IExplorerCommand = factory.CreateInstance(None::<&IUnknown>).unwrap();
        assert_eq!(
            string_of(held.GetTitle(None::<&IShellItemArray>).unwrap()),
            "Convert to"
        );
        // Alive objects keep the DLL loaded.
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        factory.LockServer(true).unwrap();
        factory.LockServer(false).unwrap();
        factory.LockServer(false).unwrap();
    }
}

#[test]
fn com_is_refused_what_it_may_not_have() {
    // SAFETY: plain calls; the out pointers are to locals or null on purpose.
    unsafe {
        let mut raw: *mut c_void = std::ptr::null_mut();
        let other = GUID::from_u128(1);
        assert_eq!(
            DllGetClassObject(&other, &IClassFactory::IID, &mut raw),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert!(raw.is_null());
        assert_eq!(
            DllGetClassObject(std::ptr::null(), &IClassFactory::IID, &mut raw),
            E_POINTER
        );
        assert_eq!(
            DllGetClassObject(&CLSID_CONVERT_TO, std::ptr::null(), &mut raw),
            E_POINTER
        );
        assert_eq!(
            DllGetClassObject(&CLSID_CONVERT_TO, &IClassFactory::IID, std::ptr::null_mut()),
            E_POINTER
        );
        // A factory won't aggregate, and won't make what it isn't asked for.
        let f = factory();
        let outer: IUnknown = factory().into();
        let made: Result<IExplorerCommand> = f.CreateInstance(&outer);
        let err = made.unwrap_err();
        assert_eq!(err.code(), CLASS_E_NOAGGREGATION);
        let made: Result<IShellItemArray> = f.CreateInstance(None::<&IUnknown>);
        let err = made.unwrap_err();
        assert_ne!(err.code(), S_OK);
    }
}

#[test]
fn the_class_id_is_the_one_the_package_registers() {
    assert_eq!(
        format!("{:?}", CLSID_CONVERT_TO).to_uppercase(),
        "47A08E5C-4891-4029-8C76-E6739679A05E"
    );
}
