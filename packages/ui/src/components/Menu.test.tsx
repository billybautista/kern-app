import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Button } from "./Button";
import { Menu } from "./Menu";

afterEach(cleanup);

describe("Menu @AC-1", () => {
  it("navigates items with arrow keys and selects with Enter @AC-1", async () => {
    const onFirst = vi.fn();
    const onSecond = vi.fn();

    render(
      <Menu.Root>
        <Menu.Trigger asChild>
          <Button>Acciones</Button>
        </Menu.Trigger>
        <Menu.Content>
          <Menu.Item onSelect={onFirst}>Primera</Menu.Item>
          <Menu.Separator />
          <Menu.Item onSelect={onSecond}>Segunda</Menu.Item>
        </Menu.Content>
      </Menu.Root>,
    );

    const trigger = screen.getByRole("button", { name: "Acciones" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });

    await screen.findByRole("menu");
    const firstItem = screen.getByRole("menuitem", { name: "Primera" });
    const secondItem = screen.getByRole("menuitem", { name: "Segunda" });

    await waitFor(() => {
      expect(document.activeElement).toBe(firstItem);
    });

    fireEvent.keyDown(firstItem, { key: "ArrowDown" });

    await waitFor(() => {
      expect(document.activeElement).toBe(secondItem);
    });

    fireEvent.keyDown(secondItem, { key: "Enter" });

    expect(onSecond).toHaveBeenCalledTimes(1);
    expect(onFirst).not.toHaveBeenCalled();
  });
});
