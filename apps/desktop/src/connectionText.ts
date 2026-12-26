// What a connection test means, in plain words, for every screen that shows one.
import type { ConnectionReport, ErrorClass } from "./types";

export const ERROR_TITLES: Record<ErrorClass, string> = {
  missing_api_key: "API key required",
  invalid_api_key: "Invalid API key",
  authentication_failed: "Authentication failed",
  unsupported_model: "Unsupported model",
  invalid_base_url: "Invalid base URL",
  network_error: "Network error",
  timeout: "Request timed out",
  rate_limited: "Rate limit exceeded",
  provider_unavailable: "Provider unavailable",
  request_rejected: "Request rejected",
  invalid_response: "Invalid response",
  invalid_configuration: "Invalid configuration",
  not_implemented: "Not implemented",
  cancelled: "Cancelled",
};

/** What to do next, in plain words, for each failure class. */
export const NEXT_STEP: Record<ErrorClass, string> = {
  missing_api_key: "Paste your API key and press Connect.",
  invalid_api_key: "The provider did not accept this key. Check that you copied all of it, or create a new key.",
  authentication_failed: "The provider refused the sign-in. Check that the key belongs to an active account.",
  unsupported_model: "Your account cannot use this model. Choose another model.",
  invalid_base_url: "The server address is wrong. Check it and try again.",
  network_error: "EAK could not reach the provider. Check your internet connection, or that the model program is running on this computer.",
  timeout: "The provider did not answer in time. Try again.",
  rate_limited: "The provider is limiting requests, or the account is out of credit. Wait a minute or check your plan.",
  provider_unavailable: "The provider's service is not working right now. Try again later.",
  request_rejected: "The provider refused the test message. Check the model and your account limits.",
  invalid_response: "The server did not answer like this provider type. Check the provider and the server address.",
  invalid_configuration: "Some settings are missing. Check the provider, key and model.",
  not_implemented: "EAK cannot use this provider yet. Choose another one.",
  cancelled: "The test was stopped. Press Connect to try again.",
};

/** One plain sentence for a connection test result. */
export function resultSummary(r: ConnectionReport): string {
  if (r.ok) return "Connected. The model answered a test message.";
  if (r.state === "authenticated") return "Key accepted. Now choose a model.";
  if (r.error_class) return `Could not connect: ${ERROR_TITLES[r.error_class]}. ${NEXT_STEP[r.error_class]}`;
  return `Could not connect. ${r.message}`;
}
