// Names for the shells the backend found (paths). The path itself belongs in the tooltip.

const NAMES: Record<string, string> = { cmd: "Command Prompt", powershell: "PowerShell", pwsh: "PowerShell 7" };

export function shellLabel(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  const file = parts[parts.length - 1] ?? path;
  const kind = file.toLowerCase().replace(/\.exe$/, "");
  // Windows has two programs called bash.exe: Git's own, and the one that enters WSL.
  if (kind === "bash" && file.toLowerCase().endsWith(".exe")) return parts.some((p) => p.toLowerCase() === "git") ? "Git Bash" : "Bash (WSL)";
  return NAMES[kind] ?? kind;
}

/** One entry per shell; two shells with one name also show their folder. */
export function shellChoices(paths: string[]): { path: string; label: string }[] {
  const labels = paths.map(shellLabel);
  return paths.map((path, i) => ({
    path,
    label: labels.filter((l) => l === labels[i]).length > 1 ? `${labels[i]} (${path.replace(/[\\/][^\\/]*$/, "")})` : labels[i],
  }));
}
