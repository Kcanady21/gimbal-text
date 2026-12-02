// SPDX-License-Identifier: GPL-3.0-or-later
//! Nixd defaults. The expressions are evaluated by nixd when it serves options.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::outline::defines_nixos_configurations;

pub(super) fn find_flake(project: Option<&Path>) -> Option<PathBuf> {
    find_in([Path::new("/etc/gimbal"), Path::new("/etc/nixos")], project)
}

fn find_in(system: [&Path; 2], project: Option<&Path>) -> Option<PathBuf> {
    system
        .into_iter()
        .find(|folder| folder.join("flake.nix").is_file())
        .or_else(|| {
            let folder = project?;
            let source = std::fs::read_to_string(folder.join("flake.nix")).ok()?;
            defines_nixos_configurations(&source).then_some(folder)
        })
        .map(Path::to_path_buf)
}

pub(super) fn hostname() -> String {
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .into_iter()
        .find_map(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            let name = text.trim();
            (!name.is_empty()).then(|| name.to_owned())
        })
        .unwrap_or_default()
}

fn quoted(value: &str) -> String {
    let mut literal = String::from("\"");
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\n' => literal.push_str("\\n"),
            '\r' => literal.push_str("\\r"),
            '\t' => literal.push_str("\\t"),
            '$' if chars.peek() == Some(&'{') => literal.push_str("\\$"),
            other => literal.push(other),
        }
    }
    literal.push('"');
    literal
}

pub(super) fn settings(
    flake: Option<&Path>,
    hostname: &str,
    nixfmt: bool,
    overrides: Option<&Value>,
) -> Option<Value> {
    let mut settings = json!({});
    if let Some(flake) = flake.and_then(Path::to_str) {
        let flake = format!("builtins.getFlake {}", quoted(flake));
        let hostname = quoted(hostname);
        let selected = format!(
            "let cs = ({flake}).nixosConfigurations; n = {hostname}; \
             in if cs ? ${{n}} then cs.${{n}} else cs.${{builtins.head (builtins.attrNames cs)}}"
        );
        settings = json!({
            "nixpkgs": { "expr": format!("import ({flake}).inputs.nixpkgs {{ }}") },
            "options": {
                "nixos": { "expr": format!("({selected}).options") },
                "home-manager": { "expr": format!(
                    "let opts = ({selected}).options; in \
                     if opts ? home-manager.users.type.getSubOptions \
                     then opts.home-manager.users.type.getSubOptions [ ] else {{ }}"
                ) },
            }
        });
    }
    if nixfmt {
        settings["formatting"] = json!({ "command": ["nixfmt"] });
    }
    if let Some(overrides) = overrides {
        overlay(&mut settings, overrides);
    }
    (settings != json!({})).then_some(settings)
}

fn overlay(settings: &mut Value, overrides: &Value) {
    match (settings, overrides) {
        (Value::Object(settings), Value::Object(overrides)) => {
            for (key, value) in overrides {
                overlay(settings.entry(key).or_insert(Value::Null), value);
            }
        }
        (settings, overrides) => *settings = overrides.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_flake_wins_and_a_project_must_define_nixos_configurations() {
        let mut scratch =
            std::path::PathBuf::from(format!("/tmp/gimbal-text-nixd-{}", std::process::id()));
        for sequence in 0.. {
            scratch.set_extension(sequence.to_string());
            match std::fs::create_dir(&scratch) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        }
        let [gimbal, nixos, project] = ["gimbal", "nixos", "project"].map(|dir| {
            let folder = scratch.join(dir);
            std::fs::create_dir(&folder).unwrap();
            folder
        });
        let detect = || find_in([&gimbal, &nixos], Some(&project));
        std::fs::write(
            project.join("flake.nix"),
            "{ outputs = _: { packages.x = {}; }; }",
        )
        .unwrap();
        assert_eq!(detect(), None);
        std::fs::write(
            project.join("flake.nix"),
            "{ outputs = _: { nixosConfigurations.x = {}; }; }",
        )
        .unwrap();
        assert_eq!(detect(), Some(project.clone()));
        std::fs::write(nixos.join("flake.nix"), "{}").unwrap();
        assert_eq!(detect(), Some(nixos.clone()));
        std::fs::write(gimbal.join("flake.nix"), "{}").unwrap();
        assert_eq!(detect(), Some(gimbal));
        std::fs::remove_dir_all(scratch).unwrap();
    }

    #[test]
    fn expressions_quote_paths_and_hosts_and_defer_the_configuration_choice() {
        let folder = Path::new("/home/sample/A folder/\"test\"\\${literal}");
        let settings = settings(Some(folder), "host \"${name}", true, None).unwrap();
        assert_eq!(
            settings["nixpkgs"]["expr"],
            r#"import (builtins.getFlake "/home/sample/A folder/\"test\"\\\${literal}").inputs.nixpkgs { }"#
        );
        let nixos = settings["options"]["nixos"]["expr"].as_str().unwrap();
        assert!(nixos.contains(r#"n = "host \"\${name}";"#));
        assert!(nixos.contains(
            "if cs ? ${n} then cs.${n} else cs.${builtins.head (builtins.attrNames cs)}"
        ));
        assert!(nixos.ends_with(".options"));
        let home = settings["options"]["home-manager"]["expr"]
            .as_str()
            .unwrap();
        assert!(home.contains("if opts ? home-manager.users.type.getSubOptions"));
        assert!(home.ends_with("getSubOptions [ ] else { }"));
        assert_eq!(settings["formatting"]["command"], json!(["nixfmt"]));
    }

    #[test]
    fn overrides_replace_individual_keys_and_the_no_flake_case_keeps_defaults() {
        let overrides = json!({ "options": { "nixos": { "expr": "custom" } }, "formatting": { "command": ["custom", "-"] } });
        let merged = settings(
            Some(Path::new("/etc/gimbal")),
            "host",
            true,
            Some(&overrides),
        )
        .unwrap();
        assert_eq!(merged["options"]["nixos"]["expr"], "custom");
        assert!(merged["options"]["home-manager"]["expr"].is_string());
        assert!(merged["nixpkgs"]["expr"].is_string());
        assert_eq!(merged["formatting"]["command"], json!(["custom", "-"]));
        assert_eq!(settings(None, "host", false, None), None);
        assert_eq!(
            settings(None, "host", true, None),
            Some(json!({"formatting":{"command":["nixfmt"]}}))
        );
    }
}
