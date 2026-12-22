"use client";

import { useRouter } from "next/navigation";
import { useTranslations } from "next-intl";
import type React from "react";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useState,
} from "react";
import { createResultApi } from "@/lib/api/base";
import {
  adoptTokens,
  exchangeLoginCode,
  isSignedInByCookie,
  sessionReady,
  usesCookieSession,
} from "@/lib/api/cloud-session";
import { handleApiError } from "@/lib/api/handle-api-error";
import {
  acceptSession,
  clearSession,
  endSessionOnServer,
  hasSession,
  type Session,
  sessionHeaders,
} from "@/lib/api/session";
import { deleteAccount } from "@/lib/api/user-service";
import { forgetQueueOwner, rememberQueueOwner } from "@/lib/background-sync";
import {
  clearQueuedRequests,
  purgeOldEntries,
} from "@/lib/background-sync-queue";
import {
  type AccountType,
  getActiveAccount,
  setActiveAccount,
} from "@/lib/runtime/router";
import type { LoginUser, RegisterUser, User } from "@/types/user-types";

// .unwrap() keeps this context's public contract throwing (Q109/etapa 19 doesn't
// migrate context/auth-context.tsx's own signature, only lib/api/*-service.ts).
const authApi = createResultApi("auth");

interface AuthContextType {
  user: User | null;
  account: AccountType;
  githubSignIn: (token: string, refreshToken?: string) => void;
  finishOAuthLogin: (code: string) => Promise<boolean>;
  isLoading: boolean;
  isAuthenticated: boolean;
  signIn: (data: LoginUser, account?: AccountType) => Promise<void>;
  signOut: () => Promise<void>;
  register: (data: RegisterUser, account?: AccountType) => Promise<void>;
  deleteProfile: () => Promise<void>;
}

const AuthContext = createContext<AuthContextType | undefined>(undefined);

export function AuthProvider({
  children,
}: {
  children: React.ReactNode;
}): React.ReactNode {
  const t = useTranslations("api_errors");
  const [user, setUser] = useState<User | null>(null);
  const [account, setAccount] = useState<AccountType>("cloud");
  const [isLoading, setIsLoading] = useState(true);
  const router = useRouter();

  const enter = useCallback((profile: User) => {
    rememberQueueOwner(profile.id);
    setUser(profile);
  }, []);

  // biome-ignore lint/correctness/useExhaustiveDependencies: hidratação de sessão deve rodar só uma vez, na montagem
  useEffect(() => {
    async function loadUserFromSession() {
      const current = getActiveAccount();
      setAccount(current);
      purgeOldEntries().catch(() => {});
      await sessionReady();

      if (!(await hasSession(current))) {
        setIsLoading(false);
        return;
      }

      try {
        const profile = (await authApi.get<User>("/user/me")).unwrap();
        enter(profile);
      } catch (err) {
        handleApiError({ err, t });
        // A session in cookies that is still valid outlives a failed request.
        const survives =
          current === "cloud" && usesCookieSession() && isSignedInByCookie();
        if (!survives) signOut();
      } finally {
        setIsLoading(false);
      }
    }

    loadUserFromSession();
  }, []);

  const githubSignIn = useCallback(
    async (token: string, refreshToken?: string) => {
      setActiveAccount("cloud");
      setAccount("cloud");

      await adoptTokens({
        accessToken: token,
        refreshToken: refreshToken ?? "",
        expiresInSecs: 15 * 60,
      });

      const profile = (await authApi.get<User>("/user/me")).unwrap();

      enter(profile);
      router.push("/notebook");
      router.refresh();
    },
    [router, enter],
  );

  const finishOAuthLogin = useCallback(
    async (code: string) => {
      setActiveAccount("cloud");
      setAccount("cloud");

      if (!(await exchangeLoginCode(code))) return false;

      const profile = await authApi.get<User>("/user/me");
      if (profile.isErr()) return false;

      enter(profile.data);
      router.replace("/notebook");
      router.refresh();
      return true;
    },
    [router, enter],
  );

  const signIn = useCallback(
    async (data: LoginUser, target: AccountType = account) => {
      setActiveAccount(target);
      setAccount(target);

      await sessionReady();
      const session = (
        await authApi.post<Session>("/user/login", data, {
          headers: sessionHeaders(target),
        })
      ).unwrap();

      acceptSession(session, target);

      const profile = (await authApi.get<User>("/user/me")).unwrap();

      enter(profile);
      router.push("/notebook");
      router.refresh();
    },
    [account, router, enter],
  );

  const register = useCallback(
    async (data: RegisterUser, target: AccountType = account) => {
      setActiveAccount(target);
      setAccount(target);

      await sessionReady();
      const session = (
        await authApi.post<Session>(
          "/user/register",
          { ...data, primaryProvider: "Email" },
          { headers: sessionHeaders(target) },
        )
      ).unwrap();

      acceptSession(session, target);

      const profile = (await authApi.get<User>("/user/me")).unwrap();

      enter(profile);
      router.push("/notebook");
      router.refresh();
    },
    [account, router, enter],
  );

  const deleteProfile = useCallback(async () => {
    (await deleteAccount()).unwrap();

    await endSessionOnServer(account);
    forgetQueueOwner();
    await clearQueuedRequests().catch(() => {});
    clearSession(account);
    setUser(null);
    router.push("/");
  }, [account, router]);

  const signOut = useCallback(async () => {
    // Revoke on the server before forgetting locally: without this the refresh
    // token would stay valid for thirty days for anyone holding a copy of it.
    await endSessionOnServer(account);
    forgetQueueOwner();

    clearSession(account);
    setUser(null);
  }, [account]);

  return (
    <AuthContext.Provider
      value={{
        deleteProfile,
        githubSignIn,
        finishOAuthLogin,
        user,
        account,
        isLoading,
        register,
        isAuthenticated: !!user,
        signIn,
        signOut,
      }}
    >
      {children}
    </AuthContext.Provider>
  );
}

export function useAuth() {
  const context = useContext(AuthContext);
  if (context === undefined) {
    throw new Error("useAuth must be used within an AuthProvider");
  }
  return context;
}
