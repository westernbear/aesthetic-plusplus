//! What `BlenderBpy` hands Blender: none of this process's secrets, and a private folder.
#![cfg(unix)]

use aesthetic_plusplus_agent::{BlenderBpy, SceneBackend};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[test]
fn blender_starts_without_the_environment_and_writes_only_into_a_private_folder() {
    let root = std::env::temp_dir().join(format!("aes-spawn-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    // The only test in its binary: nothing else reads the environment meanwhile.
    unsafe {
        std::env::set_var("TMPDIR", &root);
        std::env::set_var("AES_SECRET", "key");
    }
    // A stand-in Blender: it keeps its environment and the first request, then exits unanswered.
    let fake = root.join("blender");
    let script =
        "#!/bin/sh\n[ -e {0}/env ] || env > {0}/env\nread -r request && printf '%s\\n' \"$request\" >> {0}/requests\n";
    std::fs::write(&fake, script.replace("{0}", &root.display().to_string())).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let folders = || -> Vec<PathBuf> {
        let names = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().path());
        names.filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("aes-bpy-")).collect()
    };

    let mut bpy = BlenderBpy::spawn(&fake).unwrap();
    let mut assets = aes_assets::Registry::open(&root.join("reg")).unwrap();
    assert!(bpy.scene("import bpy\n", &mut assets, &mut vec![]).is_none());
    // That Blender exited, so another took its place, in a folder of its own.
    let requests = std::fs::read_to_string(root.join("requests")).unwrap();
    let request: serde_json::Value = serde_json::from_str(requests.lines().next().unwrap()).unwrap();
    let first = Path::new(request["gltf"].as_str().unwrap()).parent().unwrap();
    let now = folders();
    assert!(!first.exists() && now.len() == 1, "{first:?} {now:?}");
    assert_eq!(std::fs::metadata(&now[0]).unwrap().permissions().mode() & 0o777, 0o700);
    let env = std::fs::read_to_string(root.join("env")).unwrap();
    assert!(env.contains("PATH=") && !env.contains("AES_SECRET"), "{env}");
    drop(bpy);
    assert!(folders().is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}
