use std::{fs, path::Path, process::Command};

fn kiln(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kiln"));
    c.current_dir(dir)
        .args(["workflow", "--library", "library"]);
    c
}

#[test]
fn save_pin_list_run_and_protect_existing_files() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let input = dir.join("original.png");
    image::RgbImage::new(320, 160).save(&input).unwrap();
    let before = fs::read(&input).unwrap();
    let save = || {
        kiln(dir)
            .args([
                "save",
                "For email",
                "jpg",
                "resize=160",
                "remove-location",
                "--pin",
            ])
            .output()
            .unwrap()
    };
    let result = save();
    assert!(
        result.status.success(),
        "{:?}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!save().status.success());
    let spec = fs::read_to_string(dir.join("library/For email.toml")).unwrap();
    assert!(spec.contains("pinned = true"));
    assert!(!spec.contains("original"));
    let list = kiln(dir).arg("list").output().unwrap();
    assert!(String::from_utf8_lossy(&list.stdout).contains("For email"));
    let out = dir.join("out");
    fs::create_dir(&out).unwrap();
    let result = kiln(dir)
        .args(["run", "For email", "original.png", "-o", "out"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{:?}",
        String::from_utf8_lossy(&result.stderr)
    );
    let files: Vec<_> = fs::read_dir(out).unwrap().collect();
    assert_eq!(files.len(), 1);
    let p = files[0].as_ref().unwrap().path();
    assert_eq!(p.extension().unwrap(), "jpg");
    assert_eq!(image::image_dimensions(p).unwrap(), (160, 80));
    assert_eq!(fs::read(input).unwrap(), before);
    assert!(!dir.join("original.jpg").exists());
}

#[test]
fn total_size_has_a_single_limit_and_cannot_mix_with_per_file_size() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let image = image::RgbImage::from_fn(256, 256, |x, y| {
        image::Rgb([(x * y) as u8, y as u8, x as u8])
    });
    for name in ["one.jpg", "two.jpg", "three.jpg"] {
        image.save(dir.join(name)).unwrap();
    }
    fs::create_dir(dir.join("out")).unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_kiln"))
            .current_dir(dir)
            .args([
                "tool",
                "smaller",
                "one.jpg",
                "two.jpg",
                "three.jpg",
                "--total-size",
                "25KB",
                "--out-dir",
                "out",
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    assert!(!run(&["--max-size", "5KB"]).status.success());
    let r = run(&[]);
    assert!(
        r.status.success(),
        "{:?}",
        String::from_utf8_lossy(&r.stderr)
    );
    let sizes = fs::read_dir(dir.join("out"))
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .collect::<Vec<_>>();
    assert_eq!(sizes.len(), 3);
    assert!(sizes.iter().sum::<u64>() <= 25000);
}

#[test]
fn refused_steps_and_names_never_write_files() {
    let d = tempfile::tempdir().unwrap();
    for args in [
        ["save", "../escape", "jpg"],
        ["save", "test", "resize=1"],
        ["save", "COM1", "mp3"],
        ["save", "test", "not-an-ext"],
    ] {
        assert!(!kiln(d.path()).args(args).output().unwrap().status.success());
    }
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);
}
