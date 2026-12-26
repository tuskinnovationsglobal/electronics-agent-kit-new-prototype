//! Tools EAK can find, version, sign in and start in a terminal tab, but not yet connect or run
//! headless: their MCP-registration commands are not confirmed, so those actions say so. None has
//! a sign-in status command EAK can rely on, so their sign-in is "unknown", never "yes".

use crate::AgentTool;

pub struct Generic {
    id: &'static str,
    label: &'static str,
    program: &'static str,
    install_url: &'static str,
    /// Install command for a POSIX shell, and for PowerShell on Windows.
    install: (&'static str, &'static str),
    /// Arguments that start the tool's own sign-in; none = the tool asks when it starts.
    login: &'static [&'static str],
    note: &'static str,
}

impl Generic {
    /// OpenCode: `opencode auth login` is its sign-in (https://opencode.ai/docs/cli/providers).
    /// Its installer script does not support Windows package managers; npm does.
    pub fn opencode() -> Generic {
        Generic {
            id: "opencode",
            label: "OpenCode",
            program: "opencode",
            install_url: "https://opencode.ai/docs/",
            install: (
                "curl -fsSL https://opencode.ai/v2/install | bash",
                "npm install -g @opencode/cli",
            ),
            login: &["auth", "login"],
            note: "Asks in the terminal which provider account to use.",
        }
    }
    /// Gemini CLI has no login command: `gemini` offers "Sign in with Google" when it starts
    /// (https://geminicli.com/docs/get-started/authentication/).
    pub fn gemini() -> Generic {
        Generic {
            id: "gemini",
            label: "Gemini CLI",
            program: "gemini",
            install_url: "https://geminicli.com/docs/get-started/installation/",
            install: (
                "npm install -g @google/gemini-cli",
                "npm install -g @google/gemini-cli",
            ),
            login: &[],
            note: "Choose \"Sign in with Google\" in the terminal. Google says free and Google One accounts have moved to Antigravity CLI, which EAK does not support yet.",
        }
    }
    /// Kimi Code: `kimi login` shows a web address and a code
    /// (https://moonshotai.github.io/kimi-code/en/reference/kimi-command.html).
    pub fn kimi() -> Generic {
        Generic {
            id: "kimi",
            label: "Kimi Code",
            program: "kimi",
            install_url: "https://moonshotai.github.io/kimi-code/en/guides/getting-started.html",
            install: (
                "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash",
                "irm https://code.kimi.com/kimi-code/install.ps1 | iex",
            ),
            login: &["login"],
            note: "Shows a web address and a code in the terminal: open the address and enter the code.",
        }
    }
}

impl AgentTool for Generic {
    fn id(&self) -> &'static str {
        self.id
    }
    fn label(&self) -> &'static str {
        self.label
    }
    fn program(&self) -> &'static str {
        self.program
    }
    fn install_url(&self) -> &'static str {
        self.install_url
    }
    fn install_command(&self) -> Option<&'static str> {
        Some(if cfg!(windows) {
            self.install.1
        } else {
            self.install.0
        })
    }
    fn sign_in_note(&self) -> Option<&'static str> {
        Some(self.note)
    }
    fn login_args(&self) -> Option<Vec<String>> {
        Some(self.login.iter().map(|s| s.to_string()).collect())
    }
}
