//! Shell integration without setup: shells started by the terminal load a small script that marks prompts, commands
//! and their output (OSC 133). The user's own startup files load as always and are never changed.

use std::path::Path;

/// Arguments that leave a shell interactive. With any other the shell is started as asked, without the script.
const PLAIN_ARGS: &[&str] = &["-l", "-i", "--login", "--interactive"];

const ZSHENV: &str = include_str!("../shell/zshenv");
const BASH: &str = include_str!("../shell/integration.bash");
const FISH: &str = include_str!("../shell/integration.fish");

/// How to start a shell so that it loads the script.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Launch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Prepare `shell` started with `args`: write its script below `dir` and return the changed start. `zdotdir` is the
/// value of `ZDOTDIR` the shell would get. `None` for other programs, special arguments, or when `dir` is not writable.
pub(crate) fn prepare(
    shell: &str,
    args: &[String],
    zdotdir: Option<String>,
    dir: &Path,
) -> Option<Launch> {
    if args.iter().any(|a| !PLAIN_ARGS.contains(&a.as_str())) {
        return None;
    }
    let login = |a: &String| a == "-l" || a == "--login";
    match shell.rsplit('/').next()? {
        "zsh" => {
            let dir = dir.join("zsh");
            write(&dir.join(".zshenv"), ZSHENV)?;
            let mut env = vec![("ZDOTDIR".to_owned(), dir.to_str()?.to_owned())];
            env.extend(zdotdir.map(|z| ("MAHZENTERM_ZDOTDIR".to_owned(), z)));
            Some(Launch {
                args: args.to_vec(),
                env,
            })
        }
        "bash" => {
            let file = dir.join("integration.bash");
            write(&file, BASH)?;
            let mut new = vec!["--rcfile".to_owned(), file.to_str()?.to_owned()];
            // A login shell would skip the file; the file loads what a login shell loads.
            new.extend(args.iter().filter(|a| !login(a)).cloned());
            let env = if args.iter().any(login) {
                vec![("MAHZENTERM_LOGIN".to_owned(), "1".to_owned())]
            } else {
                Vec::new()
            };
            Some(Launch { args: new, env })
        }
        "fish" => {
            let file = dir.join("integration.fish");
            write(&file, FISH)?;
            let mut new = args.to_vec();
            new.push("-C".to_owned());
            new.push(format!(
                "source {}",
                mahzenterm_platform::quote_path(&file)?
            ));
            Some(Launch {
                args: new,
                env: Vec::new(),
            })
        }
        _ => None,
    }
}

/// Write `text` unless the file holds it already.
fn write(path: &Path, text: &str) -> Option<()> {
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Some(());
    }
    mahzenterm_platform::write_private(path, text.as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn each_shell_is_pointed_at_its_script() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let zsh = prepare("/bin/zsh", &args(&["-l"]), Some("/z".into()), d).unwrap();
        assert_eq!(zsh.args, ["-l"]);
        assert_eq!(zsh.env[1], ("MAHZENTERM_ZDOTDIR".into(), "/z".into()));
        assert!(d.join("zsh/.zshenv").is_file());
        let bash = prepare("bash", &args(&["-l", "-i"]), None, d).unwrap();
        assert_eq!(
            (bash.args[0].as_str(), bash.args[2].as_str()),
            ("--rcfile", "-i")
        );
        assert_eq!(bash.args.len(), 3);
        assert_eq!(bash.env.len(), 1);
        let fish = prepare("/usr/bin/fish", &[], None, d).unwrap();
        assert!(fish.args[1].starts_with("source "));
    }

    #[test]
    fn scripts_and_other_programs_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            prepare("/bin/zsh", &args(&["-c", "ls"]), None, dir.path()),
            None
        );
        assert_eq!(prepare("/usr/bin/htop", &[], None, dir.path()), None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
