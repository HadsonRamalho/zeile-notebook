import createNextIntlPlugin from "next-intl/plugin";
import { securityHeaders } from "./lib/security-headers.mjs";

const withNextIntl = createNextIntlPlugin();

/** @type {import('next').NextConfig} */
const config = {
  reactStrictMode: false,
  output: process.env.NEXT_DESKTOP === "1" ? "standalone" : undefined,
  images: { unoptimized: true },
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
