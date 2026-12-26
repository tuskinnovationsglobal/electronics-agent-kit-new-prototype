// Web pages EAK opens in the person's own browser. Only addresses found in the provider's own
// documentation. Each one must be on a site `signin.rs` (SITES) knows; a Rust test checks this file.

/** Where to create an API key. A provider without an entry gets no link rather than a guess. */
export const KEY_PAGES: Record<string, string> = {
  anthropic: "https://console.anthropic.com/settings/keys",
  openai: "https://platform.openai.com/api-keys",
  google: "https://aistudio.google.com/app/apikey",
  openrouter: "https://openrouter.ai/keys",
  mistral: "https://console.mistral.ai/api-keys",
  groq: "https://console.groq.com/keys",
  xai: "https://console.x.ai/team/default/api-keys",
  deepseek: "https://platform.deepseek.com/api_keys",
  cerebras: "https://cloud.cerebras.ai/",
  together: "https://api.together.ai/settings/projects/~current/api-keys",
  fireworks: "https://app.fireworks.ai/settings/users/api-keys",
  nvidia: "https://build.nvidia.com/explore/discover",
};

/** Programs that run models on this computer, and where to get them. */
export const LOCAL_PROGRAMS = [
  { provider: "ollama", label: "Ollama", url: "https://ollama.com/download" },
  { provider: "lmstudio", label: "LM Studio", url: "https://lmstudio.ai/download" },
] as const;
