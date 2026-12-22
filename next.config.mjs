import createNextIntlPlugin from "next-intl/plugin";
import { securityHeaders } from "./lib/security-headers.mjs";

// On Vercel, vercel.json forwards these calls with the proxy secret. Anywhere else,
// without ZEILE_API_ORIGIN the page keeps the session itself.
function siteApiRewrites({ VERCEL, ZEILE_API_ORIGIN }) {
  if (VERCEL || !ZEILE_API_ORIGIN) return [];
  return [
    {
      source: "/backend/:path*",
      destination: `${ZEILE_API_ORIGIN}/api/:path*`,
    },
  ];
}

const withNextIntl = createNextIntlPlugin();

/** @type {import('next').NextConfig} */
const config = {
  reactStrictMode: false,
  output: process.env.NEXT_DESKTOP === "1" ? "standalone" : undefined,
  images: { unoptimized: true },
  rewrites: async () => siteApiRewrites(process.env),
  headers: async () => securityHeaders(process.env),
  webpack: (config) => {
    config.experiments = {
      ...config.experiments,
      asyncWebAssembly: true,
    };

    return config;
  },
};

export default withNextIntl(config);
