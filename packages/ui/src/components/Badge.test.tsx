import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Badge, type BadgeTone } from "./Badge";

afterEach(cleanup);

describe("Badge @AC-1", () => {
  it.each<BadgeTone>(["neutral", "success", "warning", "danger", "info"])(
    "renders %s tone variant @AC-1",
    (tone) => {
      render(<Badge tone={tone}>Estado {tone}</Badge>);

      const badge = screen.getByText(`Estado ${tone}`);
      expect(badge.getAttribute("data-tone")).toBe(tone);
    },
  );
});
