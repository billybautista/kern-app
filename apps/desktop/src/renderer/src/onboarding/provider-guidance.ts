import type { ProviderInfo } from "protocol-ts";
import type { BadgeTone } from "ui";
import type { I18nKey } from "../i18n";

export interface ProviderStatusPresentation {
  badgeTone: BadgeTone;
  badgeKey: I18nKey;
  installedKey: I18nKey;
  guidanceKey: I18nKey | null;
}

type KnownProviderId = "claude" | "codex" | "cursor" | "antigravity";

const KNOWN_PROVIDER_GUIDES: Record<
  KnownProviderId,
  { install: I18nKey; login: I18nKey; unknown: I18nKey }
> = {
  claude: {
    install: "onboarding.guide.claude.install",
    login: "onboarding.guide.claude.login",
    unknown: "onboarding.guide.claude.unknown",
  },
  codex: {
    install: "onboarding.guide.codex.install",
    login: "onboarding.guide.codex.login",
    unknown: "onboarding.guide.codex.unknown",
  },
  cursor: {
    install: "onboarding.guide.cursor.install",
    login: "onboarding.guide.cursor.login",
    unknown: "onboarding.guide.cursor.unknown",
  },
  antigravity: {
    install: "onboarding.guide.antigravity.install",
    login: "onboarding.guide.antigravity.login",
    unknown: "onboarding.guide.antigravity.unknown",
  },
};

const GENERIC_GUIDES = {
  install: "onboarding.guide.generic.install" as const,
  login: "onboarding.guide.generic.login" as const,
  unknown: "onboarding.guide.generic.unknown" as const,
};

function guidesFor(providerId: string): {
  install: I18nKey;
  login: I18nKey;
  unknown: I18nKey;
} {
  if (providerId in KNOWN_PROVIDER_GUIDES) {
    return KNOWN_PROVIDER_GUIDES[providerId as KnownProviderId];
  }
  return GENERIC_GUIDES;
}

export function describeProviderStatus(
  provider: ProviderInfo,
): ProviderStatusPresentation {
  const guides = guidesFor(provider.id);

  if (!provider.installed || provider.statusNote === "binary_not_found") {
    return {
      badgeTone: "danger",
      badgeKey: "onboarding.status.notInstalled",
      installedKey: "onboarding.notInstalled",
      guidanceKey: guides.install,
    };
  }

  if (provider.authenticated === "authenticated") {
    return {
      badgeTone: "success",
      badgeKey: "onboarding.status.ready",
      installedKey: "onboarding.installed",
      guidanceKey: null,
    };
  }

  if (provider.authenticated === "unauthenticated") {
    return {
      badgeTone: "warning",
      badgeKey: "onboarding.status.unauthenticated",
      installedKey: "onboarding.installed",
      guidanceKey: guides.login,
    };
  }

  return {
    badgeTone: "neutral",
    badgeKey: "onboarding.status.unknown",
    installedKey: "onboarding.installed",
    guidanceKey: guides.unknown,
  };
}
