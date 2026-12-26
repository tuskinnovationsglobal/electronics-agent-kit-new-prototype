//! The welcome lines at the top of a new shell. The text comes from outside this crate (a project
//! name is free text), so it is reduced to characters that no shell or terminal acts on.

use std::path::Path;

/// `line` with every character that could end a string, start another command, expand a variable
/// or move the cursor replaced by `_`.
pub fn plain(line: &str) -> String {
    line.chars()
        .map(|c| {
            if c.is_alphanumeric() || " _-.,:;()+#@/`".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// How the shell itself prints `lines` before its first prompt: its arguments and extra
/// environment. Empty for a shell EAK does not know, which then starts without them.
/// `lines` must have gone through [`plain`].
pub fn printed_by(shell: &str, lines: &[String]) -> (Vec<String>, Vec<(String, String)>) {
    // Both separators, so that a Windows path is read the same way everywhere.
    let file = shell.rsplit(['/', '\\']).next().unwrap_or(shell);
    let kind = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if lines.is_empty() {
        return (Vec::new(), Vec::new());
    }
    match kind.as_str() {
        "cmd" => {
            let echo: String = lines.iter().map(|l| format!("echo {l}&")).collect();
            (vec!["/K".into(), format!("{echo}echo.")], Vec::new())
        }
        "powershell" | "pwsh" => {
            let print: String = lines
                .iter()
                .map(|l| format!("Write-Host '{l}'; "))
                .collect();
            let args = vec!["-NoExit".into(), "-Command".into(), print];
            (args, Vec::new())
        }
        // Bash runs this once before its first prompt and then forgets it, so programs started
        // later do not inherit it.
        "bash" => {
            let quoted: String = lines.iter().map(|l| format!(" '{l}'")).collect();
            let print = format!("printf '%s\\n'{quoted}; unset PROMPT_COMMAND");
            (Vec::new(), vec![("PROMPT_COMMAND".into(), print)])
        }
        _ => (Vec::new(), Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_a_shell_would_act_on_is_removed() {
        assert_eq!(
            plain("Board & del *.* | \"x\" %PATH% $(id) 'q' \u{2019} \x1b[2J\r\n<a>^!"),
            "Board _ del _._ _ _x_ _PATH_ _(id) _q_ _ __2J___a___"
        );
        let keep = "EAK project Motor-über 2, revision 3: `eak stage`";
        assert_eq!(plain(keep), keep);
    }

    #[test]
    fn each_shell_prints_the_lines_itself() {
        let lines = ["one (1)".to_string(), "two".to_string()];
        let (args, env) = printed_by(r"C:\WINDOWS\system32\cmd.exe", &lines);
        assert_eq!(args, ["/K", "echo one (1)&echo two&echo."]);
        assert!(env.is_empty());
        let (args, _) = printed_by("powershell.exe", &lines);
        assert_eq!(args[..2], ["-NoExit", "-Command"]);
        assert_eq!(args[2], "Write-Host 'one (1)'; Write-Host 'two'; ");
        let (args, env) = printed_by(r"C:\Program Files\Git\bin\bash.exe", &lines);
        assert!(args.is_empty());
        assert_eq!(
            env[0].1,
            "printf '%s\\n' 'one (1)' 'two'; unset PROMPT_COMMAND"
        );
        for quiet in [printed_by("nu.exe", &lines), printed_by("cmd.exe", &[])] {
            assert_eq!(quiet, (Vec::new(), Vec::new()));
        }
    }
}
