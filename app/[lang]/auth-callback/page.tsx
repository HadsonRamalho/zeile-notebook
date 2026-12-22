"use client";

import { useRouter, useSearchParams } from "next/navigation";
import { useTranslations } from "next-intl";
import { Suspense, useEffect, useRef } from "react";
import { HelixPercentLoader } from "@/components/motion/helix-percent-loader";
import { useAuth } from "@/context/auth-context";

function AuthContent() {
  const t = useTranslations("login");
  const router = useRouter();
  const searchParams = useSearchParams();
  const { githubSignIn, finishOAuthLogin } = useAuth();
  const codeInUse = useRef<string | null>(null);
  const code = searchParams.get("code");
  const token = searchParams.get("token");
  const refreshToken = searchParams.get("refresh");
  const error = searchParams.get("error") || searchParams.get("auth_error");

  useEffect(() => {
    if (code) {
      if (codeInUse.current === code) return;
      codeInUse.current = code;
      finishOAuthLogin(code).then((done) => {
        if (!done) router.replace("/login?auth_error=auth_failed");
      });
      return;
    }
    if (token) {
      githubSignIn(token, refreshToken ?? undefined);
      return;
    }
    if (error) {
      router.push(`/login?auth_error=${error}`);
      return;
    }
    if (!token) {
      router.push("/login?auth_error=auth_failed");
      return;
    }
  }, [
    code,
    token,
    refreshToken,
    error,
    router,
    githubSignIn,
    finishOAuthLogin,
  ]);

  return (
    <div className="flex h-screen w-full items-center justify-center flex-col gap-4">
      <HelixPercentLoader label={t("authenticating")} />
      <p className="text-muted-foreground animate-pulse">
        {t("authenticating")}...
      </p>
    </div>
  );
}

export default function AuthCallbackPage() {
  const tLoading = useTranslations();
  return (
    <Suspense
      fallback={
        <div className="flex h-screen w-full items-center justify-center flex-col gap-4">
          <HelixPercentLoader label={tLoading("loading")} />
          <p className="text-muted-foreground animate-pulse">
            {tLoading("loading")}
          </p>
        </div>
      }
    >
      <AuthContent />
    </Suspense>
  );
}
