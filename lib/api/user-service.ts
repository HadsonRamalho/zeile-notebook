import type {
  AuthMethods,
  OAuthProviderSlug,
  ProfileSecurityFormValues,
  UpdateUser,
} from "@/types/user-types";
import { createResultApi } from "./base";
import { sessionReady } from "./cloud-session";
import { sessionHeaders } from "./session";

const api = createResultApi("user");

export async function updateProfile(data: UpdateUser) {
  return api.patch("/user/update", data);
}

export async function deleteAccount() {
  return api.delete("/user");
}

export async function getAuthMethods() {
  return api.get<AuthMethods>("/user/auth/methods");
}

export async function startProviderLink(provider: OAuthProviderSlug) {
  await sessionReady();
  return api.post<{ url: string }>(`/user/link/${provider}`, undefined, {
    credentials: "include",
    headers: sessionHeaders("cloud"),
  });
}

export async function confirmProviderLink(
  provider: OAuthProviderSlug,
  code: string,
) {
  return api.post<void>(`/user/link/${provider}/confirm`, { code });
}

export async function unlinkProvider(provider: OAuthProviderSlug) {
  return api.delete<void>(`/user/link/${provider}`);
}

export async function updatePassword(data: ProfileSecurityFormValues) {
  return api.patch("/user/password", data);
}
