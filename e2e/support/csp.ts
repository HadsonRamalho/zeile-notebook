import type { BrowserContext } from "@playwright/test";
import type { Api } from "./api";

export const REPORT_PATH = "/csp-report";

interface Violation {
  directive: string;
  blocked: string;
}

/**
 * What the content security policy would have blocked. Documents tell through
 * an event, frames without an origin included. Workers have no document, so
 * theirs come from the reports the browser sends.
 */
export class PolicyViolations {
  private readonly seen: Violation[] = [];
  private readonly expected: string[] = [];

  constructor(private readonly api: Api) {}

  async install(context: BrowserContext) {
    await context.exposeBinding(
      "__policyViolation",
      (_source, violation: Violation) => {
        this.seen.push(violation);
      },
    );
    await context.addInitScript(() => {
      const { __policyViolation: tell } = window as unknown as {
        __policyViolation: (violation: Violation) => void;
      };
      window.addEventListener("securitypolicyviolation", (event) =>
        tell({
          directive: event.effectiveDirective,
          blocked: event.blockedURI,
        }),
      );
    });
  }

  /** The test itself asks for an address the app never uses. */
  expect(url: string) {
    this.expected.push(new URL(url).origin);
  }

  all(): string[] {
    const reported = this.api
      .requestsTo("POST", REPORT_PATH)
      .map((request) => JSON.parse(request.postData() ?? "{}")["csp-report"])
      .map((report) => ({
        directive:
          report["effective-directive"] ?? report["violated-directive"],
        blocked: report["blocked-uri"],
      }));
    return [
      ...new Set(
        [...this.seen, ...reported].map(
          ({ directive, blocked }) => `${directive} ${blocked}`,
        ),
      ),
    ];
  }

  unexpected(): string[] {
    return this.all().filter(
      (violation) =>
        !this.expected.some((origin) =>
          violation.split(" ")[1]?.startsWith(origin),
        ),
    );
  }
}
