import createMiddleware from "next-intl/middleware";

export default createMiddleware({
  locales: ["pt-br", "en"],
  defaultLocale: "pt-br",
});

export const config = {
  matcher: ["/((?!api|backend|_next|_vercel|.*\\..*).*)"],
};
