//! The programs run inside the measured terminal. Plain bash, so every terminal runs exactly the same thing.

use super::x::Rgb;

/// Screen colours the scripts paint and the harness waits for.
pub const MAGENTA: Rgb = [255, 0, 255];
pub const GREEN: Rgb = [0, 255, 0];

/// `paint R G B`: fill the whole screen with a background colour.
const PAINT: &str = r#"paint() { printf '\033[?25l\033[48;2;%d;%d;%dm\033[H\033[2J\033[0m' "$@"; }
"#;

/// `block R G B`: colour a few rows in the middle only, so a key costs a small repaint like a real echo does.
/// The size is read after a second, once the window manager has given the window its final size.
const BLOCK: &str = r#"sleep 1
read -r rows cols < <(stty size)
block() {
  local out='' r
  for ((r = rows / 2 - 3; r <= rows / 2 + 3; r++)); do
    printf -v out '%s\\033[%d;%dH\\033[48;2;%d;%d;%dm%20s' "$out" "$r" $((cols / 2 - 10)) "$@" ''
  done
  printf '%b' "\\0337$out\\033[0m\\0338"
}
"#;

/// Paint the whole screen at once (the first frame, for the startup time).
pub fn first_frame() -> String {
    format!("{PAINT}paint 255 0 255\nsleep 600\n")
}

/// Answer every key by switching the colour of the middle block.
pub fn echo() -> String {
    format!(
        "stty -echo\n{BLOCK}printf '\\033[?25l\\033[2J'\nblock 255 0 255\nn=0\n\
         while IFS= read -rsn1 _; do\n\
         if ((++n % 2)); then block 0 255 0; else block 255 0 255; fi\ndone\n"
    )
}

/// Keys are answered while text streams: the block stays in the middle, the bottom quarter scrolls.
pub fn echo_under_flood() -> String {
    let body = r#"top=$((rows * 3 / 4))
printf '\033[?25l\033[2J\033[%d;%dr\033[%d;1H' "$top" "$rows" "$top"
chunk=$(for i in {1..20}; do printf '\033[3%dmline %d of a build log with some text to shape\033[0m\n' $((i % 7 + 1)) "$i"; done)
block 255 0 255
n=0
while :; do
  printf '%s\n' "$chunk"
  if read -t 0; then
    read -rsn1 _
    if ((++n % 2)); then block 0 255 0; else block 255 0 255; fi
  fi
done
"#;
    format!("stty -echo -icanon\n{BLOCK}{body}")
}

/// Stream until Ctrl+C, then paint: the time to the paint is the time output took to stop.
pub fn interrupt() -> String {
    format!(
        "{PAINT}trap 'paint 255 0 255; sleep 600; exit' INT\n\
         yes 'a line of output that keeps coming until it is interrupted'\n"
    )
}

/// A screen of text and then nothing.
pub fn idle() -> String {
    "for i in {1..30}; do echo \"line $i: some text on an idle screen\"; done\nsleep 600\n"
        .to_owned()
}

/// One line changing 20 times a second under 50 lines of text.
pub fn spinner() -> String {
    r#"for i in {1..50}; do echo "line $i: static text above the spinner"; done
while :; do for c in '|' / - '\'; do printf '\r%s working' "$c"; sleep 0.05; done; done
"#
    .to_owned()
}

/// Coloured lines without pause.
pub fn flood() -> String {
    "yes \"$(printf '\\033[32mok\\033[0m  some build output line \\033[33mwarn\\033[0m 0123456789')\"\n"
        .to_owned()
}

/// `cat` a file and write the nanoseconds it took to `result`.
pub fn cat(file: &str, result: &str) -> String {
    format!(
        "sleep 1\nstart=$(date +%s%N)\ncat '{file}'\nend=$(date +%s%N)\n\
         echo $((end - start)) > '{result}.tmp' && mv '{result}.tmp' '{result}'\nsleep 600\n"
    )
}

/// Fill the scrollback, then idle (used by the ten tab scenario).
pub fn history() -> String {
    "for i in {1..10100}; do echo \"history line $i with a reasonable amount of text in it\"; done\nsleep 600\n"
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_script_is_valid_bash() {
        // Skipped where there is no working bash (on Windows `bash` may be the WSL stub, which fails by itself).
        let works = std::process::Command::new("bash")
            .args(["-c", "true"])
            .status()
            .is_ok_and(|s| s.success());
        if !works {
            return;
        }
        for script in [
            first_frame(),
            echo(),
            echo_under_flood(),
            interrupt(),
            idle(),
            spinner(),
            flood(),
            cat("/a", "/b"),
            history(),
        ] {
            let ok = std::process::Command::new("bash")
                .args(["-n", "-c", &script])
                .status()
                .map(|s| s.success());
            assert!(ok.is_ok_and(|ok| ok), "{script}");
        }
    }
}
