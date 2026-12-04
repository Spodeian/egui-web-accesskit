import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

/** Clicks an element with a real mouse press at its centre, as a sighted user would. */
async function clickWithMouse(page, locator) {
  await locator.scrollIntoViewIfNeeded();
  // egui lays out new windows over a few frames, so wait until the box stops moving.
  let box = await locator.boundingBox();
  for (let i = 0; i < 20; i++) {
    await locator.page().evaluate(() => new Promise((r) => requestAnimationFrame(() => r())));
    const next = await locator.boundingBox();
    const same = box && next && ["x", "y", "width", "height"].every((k) => box[k] === next[k]);
    box = next;
    if (same) break;
  }
  if (!box) throw new Error("element has no bounding box to click");
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
}

/** Waits for two animation frames, so any DOM mutation caused by the last input has run. */
async function settleFrames(page) {
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
  );
}

/** Structural rules any mirror state must satisfy; returns the violations found. */
function mirrorProblems(page) {
  return page.evaluate(() => {
    const root = document.querySelector('[data-egui-accesskit="true"]');
    const problems = [];
    const seen = new Set();
    for (const el of root.querySelectorAll("[data-accesskit-id]")) {
      if (seen.has(el.id)) problems.push(`duplicate id ${el.id}`);
      seen.add(el.id);
      const leaf = el.parentElement?.closest("button, input, textarea, a");
      if (leaf && root.contains(leaf)) problems.push(`${el.id} is nested in leaf ${leaf.id}`);
      for (const ref of [
        "aria-controls",
        "aria-describedby",
        "aria-errormessage",
        "aria-activedescendant",
      ]) {
        for (const id of (el.getAttribute(ref) ?? "").split(" ").filter(Boolean)) {
          if (!document.getElementById(id)) problems.push(`${el.id} ${ref} -> missing ${id}`);
        }
      }
      const toggles = ["aria-pressed", "aria-checked", "aria-selected"].filter((a) =>
        el.hasAttribute(a)
      );
      if (toggles.length > 1) problems.push(`${el.id} has ${toggles.join(" and ")}`);
      const ownText = [...el.childNodes].some(
        (n) => n.nodeType === Node.TEXT_NODE && n.textContent.trim()
      );
      if (ownText && el.querySelector("[data-accesskit-id]")) {
        problems.push(`${el.id} mixes its own text with mirrored children`);
      }
    }
    return problems;
  });
}

/** Collects page errors and console errors (a wasm panic surfaces as a page error). */
function collectErrors(page, errors) {
  page.on("pageerror", (err) => errors.push(err.message));
  page.on("console", (msg) => {
    if (msg.type() === "error") errors.push(msg.text());
  });
}

test.describe("egui-web-accesskit E2E", () => {
  test("mirrors widgets, passes axe-core ARIA checks, routes DOM/keyboard/password/scroll interactions, preserves focus, and tracks zoom", async ({
    page,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");

    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    // 1. Initial accessibility mirror & ARIA metadata
    const heading = overlay.getByRole("heading", {
      name: "egui-web-accesskit demo",
      level: 1,
    });
    const moreHeading = overlay.getByRole("heading", {
      name: "More controls",
      level: 2,
    });
    const liveStatus = overlay.locator('[aria-live="polite"]');
    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    const notifyCheckbox = overlay.getByRole("checkbox", {
      name: "Enable notifications",
    });
    const triCheckbox = overlay.getByRole("checkbox", {
      name: "Tri-state option",
    });
    const opacitySlider = overlay.getByRole("slider", { name: "Opacity" });
    const volumeSlider = overlay.getByRole("slider", { name: "Volume" });
    const docsLink = overlay.getByRole("link", { name: "egui docs" });
    const noteBox = overlay.getByRole("textbox", { name: "Note:" });
    const detailsBtn = overlay.getByRole("button", { name: "Advanced details" });
    const muteBtn = overlay.getByRole("button", { name: "Mute audio" });
    const compactRadio = overlay.getByRole("radio", { name: "Compact" });
    const spaciousRadio = overlay.getByRole("radio", { name: "Spacious" });
    const lockedBtn = overlay.getByRole("button", { name: "Locked action" });
    const retriesSpin = overlay.getByRole("spinbutton", { name: "Retries:" });
    const progressBar = overlay.getByRole("progressbar", {
      name: "Sync progress",
    });
    const themeCombo = overlay.getByRole("combobox", { name: "Theme" });

    await expect(heading).toHaveAttribute("aria-level", "1");
    await expect(moreHeading).toHaveAttribute("aria-level", "2");
    await expect(liveStatus).toHaveText("Audio active");
    await expect(incBtn).toBeAttached();
    await expect(incBtn).toHaveAttribute("aria-description", "Adds one to the click counter");
    await expect(notifyCheckbox).toHaveAttribute("aria-checked", "false");
    await expect(triCheckbox).toHaveAttribute("aria-checked", "mixed");
    await expect(opacitySlider).toHaveAttribute("step", "any");
    await expect(opacitySlider).toHaveValue("0.35");
    await expect(volumeSlider).toHaveAttribute("step", "5");
    await expect(volumeSlider).toHaveValue("50");
    await expect(volumeSlider).toHaveAttribute("aria-valuetext", "50%");
    await expect(docsLink).toHaveAttribute("href", "https://docs.rs/egui");
    await expect(noteBox).toHaveValue("Type here");
    await expect(detailsBtn).toHaveAttribute("aria-expanded", "false");
    await expect(muteBtn).toHaveAttribute("aria-pressed", "false");
    await expect(compactRadio).toHaveAttribute("aria-checked", "true");
    await expect(spaciousRadio).toHaveAttribute("aria-checked", "false");
    await expect(lockedBtn).toBeDisabled();
    await expect(lockedBtn).toHaveAttribute("aria-disabled", "true");
    await expect(retriesSpin).toHaveAttribute("min", "0");
    await expect(retriesSpin).toHaveAttribute("max", "10");
    await expect(retriesSpin).toHaveAttribute("step", "1");
    await expect(retriesSpin).toHaveValue("3");
    await expect(progressBar).toHaveAttribute("aria-valuenow", "75");
    await expect(themeCombo).toHaveAttribute("aria-expanded", "false");
    await expect(themeCombo).toHaveText("Dark");

    const axeResults = await new AxeBuilder({ page })
      .include('[data-egui-accesskit="true"]')
      .disableRules(["color-contrast"])
      .analyze();
    expect(axeResults.violations).toEqual([]);

    // 2. Idle wakeup & click round-trip + toggle button, live region, radio group, spinbutton
    await clickWithMouse(page, incBtn);
    await expect(overlay.getByText("Button clicked 1 times")).toBeAttached();

    await clickWithMouse(page, muteBtn);
    await expect(muteBtn).toHaveAttribute("aria-pressed", "true");
    await expect(liveStatus).toHaveText("Audio muted");

    await clickWithMouse(page, spaciousRadio);
    await expect(spaciousRadio).toHaveAttribute("aria-checked", "true");
    await expect(compactRadio).toHaveAttribute("aria-checked", "false");

    await retriesSpin.evaluate((el) => {
      el.focus();
      el.value = "7";
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await expect(retriesSpin).toHaveValue("7");

    // 2b. ComboBox open popup, hoisted options, axe-core check while open, keyboard Enter, and close
    await clickWithMouse(page, themeCombo);
    await expect(themeCombo).toHaveAttribute("aria-expanded", "true");
    const controlsId = await themeCombo.getAttribute("aria-controls");
    expect(controlsId).toBeTruthy();
    const listbox = overlay.getByRole("listbox");
    await expect(listbox).toBeAttached();
    const lightOpt = overlay.getByRole("option", { name: "Light" });
    await expect(lightOpt).toBeAttached();
    await expect(lightOpt).toHaveAttribute("aria-selected", "false");

    const comboAxe = await new AxeBuilder({ page })
      .include('[data-egui-accesskit="true"]')
      .disableRules(["color-contrast"])
      .analyze();
    expect(comboAxe.violations).toEqual([]);

    await lightOpt.focus();
    await page.keyboard.press("Enter");
    await expect(themeCombo).toHaveText("Light");
    await expect(lightOpt).toHaveAttribute("aria-selected", "true");
    await clickWithMouse(page, themeCombo);
    await expect(themeCombo).toHaveAttribute("aria-expanded", "false");

    // 2c. Modal AlertDialog + background inert trapping + axe-core check while open + close
    await clickWithMouse(page, overlay.getByRole("button", { name: "Open dialog" }));
    const modal = overlay.getByRole("alertdialog", { name: "Confirmation dialog" });
    await expect(modal).toBeAttached();
    await expect(modal).toHaveAttribute("aria-modal", "true");
    expect(await incBtn.evaluate((el) => el.closest("[inert]") !== null)).toBe(true);
    expect(await modal.evaluate((el) => el.closest("[inert]") !== null)).toBe(false);

    const modalAxe = await new AxeBuilder({ page })
      .include('[data-egui-accesskit="true"]')
      .disableRules(["color-contrast"])
      .analyze();
    expect(modalAxe.violations).toEqual([]);

    await clickWithMouse(page, overlay.getByRole("button", { name: "Close dialog" }));
    await expect(modal).toHaveCount(0);
    expect(await incBtn.evaluate((el) => el.closest("[inert]") !== null)).toBe(false);

    await clickWithMouse(page, overlay.getByRole("button", { name: "Open dialog" }));
    await expect(modal).toBeAttached();
    await overlay.getByRole("button", { name: "Close dialog" }).focus();
    await page.keyboard.press("Escape");
    await expect(modal).toHaveCount(0);
    expect(await incBtn.evaluate((el) => el.closest("[inert]") !== null)).toBe(false);

    // 3. Disclosure click & aria-expanded update
    await clickWithMouse(page, detailsBtn);
    await expect(detailsBtn).toHaveAttribute("aria-expanded", "true");
    await expect(overlay.getByText("Hidden detail text")).toBeAttached();

    // 4. Unstepped float slider preserves 0.35 and steps on ArrowRight
    await opacitySlider.focus();
    await page.keyboard.press("ArrowRight");
    await expect.poll(async () => Number(await opacitySlider.inputValue())).toBeGreaterThan(0.35);

    // 5. Sibling insertion above focused textbox keeps DOM focus, and clear resets value
    await noteBox.evaluate((el) => {
      el.focus();
      el.setSelectionRange(0, el.value.length);
    });
    // Typing must replace the whole value. Wait until the selection is really full, and still
    // full after two frames, so a late selection update from the bridge cannot be typed over.
    const fullSelection = () =>
      noteBox.evaluate((el) => el.selectionStart === 0 && el.selectionEnd === el.value.length);
    await expect.poll(fullSelection).toBe(true);
    await settleFrames(page);
    expect(await fullSelection()).toBe(true);
    await page.keyboard.type("!hello");
    await expect(overlay.getByText("Warning banner")).toBeAttached();
    await expect(noteBox).toHaveValue("!hello");
    const stillFocused = await noteBox.evaluate((el) => el === document.activeElement);
    expect(stillFocused).toBe(true);

    await page.keyboard.press("Enter");
    await expect(overlay.getByText("Note submits: 1")).toBeAttached();

    await clickWithMouse(page, overlay.getByRole("button", { name: "Clear note" }));
    await expect(noteBox).toHaveValue("");

    // 5b. IME composition defers sync until compositionend commits
    await noteBox.evaluate((el) => {
      el.focus();
      el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      el.value = "ka";
      el.dispatchEvent(
        new InputEvent("input", {
          bubbles: true,
          inputType: "insertCompositionText",
          data: "ka",
          isComposing: true,
        })
      );
    });
    const toggleWarningBtn = overlay.getByRole("button", { name: "Toggle warning" });
    await clickWithMouse(page, toggleWarningBtn);
    await expect(overlay.getByText("Warning banner")).toBeAttached();
    await expect(noteBox).toHaveValue("ka");
    await noteBox.evaluate((el) => {
      el.value = "漢";
      el.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "漢" }));
    });
    await expect(noteBox).toHaveValue("漢");
    await clickWithMouse(page, toggleWarningBtn);
    await clickWithMouse(page, overlay.getByRole("button", { name: "Clear note" }));
    await expect(noteBox).toHaveValue("");

    // 6. Multiline <textarea>, placeholder, selection sync, read-only input, and ScrollIntoView
    const bioBox = overlay.getByLabel("Bio:");
    await expect(bioBox).toHaveJSProperty("tagName", "TEXTAREA");
    await expect(bioBox).toHaveAttribute("placeholder", "Write bio");
    await expect(bioBox).toHaveAttribute("aria-multiline", "true");
    await expect(bioBox).toHaveValue("Line 1");

    await bioBox.focus();
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await page.keyboard.type("Line 2");
    await expect(bioBox).toHaveValue("Line 1\nLine 2");

    await bioBox.evaluate((el) => {
      el.setSelectionRange(0, 6);
      el.dispatchEvent(new Event("select"));
    });
    await expect
      .poll(() => bioBox.evaluate((el) => [el.selectionStart, el.selectionEnd]))
      .toEqual([0, 6]);
    const selRange = await bioBox.evaluate((el) => [el.selectionStart, el.selectionEnd]);
    expect(selRange).toEqual([0, 6]);

    const tokenBox = overlay.getByLabel("Token:");
    await expect(tokenBox).toHaveAttribute("readonly", "");
    await expect(tokenBox).toHaveAttribute("aria-readonly", "true");
    await expect(tokenBox).toHaveValue("RO-123");

    // 7. Password masking safety & ReplaceSelectedText / SetValue editing
    const pwBox = overlay.getByLabel("Password:");
    await expect(pwBox).toHaveAttribute("type", "password");
    await expect(overlay.getByText("Secret length: 6")).toBeAttached();
    const overlayHtml = await overlay.innerHTML();
    expect(overlayHtml).not.toContain("s3cr3t");
    const pwInitialValue = await pwBox.inputValue();
    expect(pwInitialValue).not.toContain("s3cr3t");
    expect(pwInitialValue.length).toBe(6);

    await pwBox.focus();
    await page.keyboard.press("End");
    await page.keyboard.type("!");
    await expect(overlay.getByText("Secret length: 7")).toBeAttached();

    await pwBox.evaluate((el) => {
      el.focus();
      el.setSelectionRange(0, el.value.length);
    });
    await page.keyboard.type("newpass12");
    await expect(overlay.getByText("Secret length: 9")).toBeAttached();

    // 8. ScrollArea ScrollIntoView on DOM focus + PageDown/PageUp scroll actions
    const topItemBtn = overlay.getByRole("button", { name: "Top item" });
    const topBefore = await topItemBtn.boundingBox();
    expect(topBefore).not.toBeNull();
    await topItemBtn.focus();
    await page.keyboard.press("PageDown");
    await expect
      .poll(async () => {
        const b = await topItemBtn.boundingBox();
        return b ? b.y : topBefore.y;
      })
      .toBeLessThan(topBefore.y - 20);

    const bottomBtn = overlay.getByRole("button", { name: "Bottom action" });
    const bottomBefore = await bottomBtn.boundingBox();
    expect(bottomBefore).not.toBeNull();
    await bottomBtn.focus();
    await expect
      .poll(async () => {
        const b = await bottomBtn.boundingBox();
        return b ? b.y : bottomBefore.y;
      })
      .toBeLessThan(bottomBefore.y - 20);

    const bottomCentered = await bottomBtn.boundingBox();
    await page.keyboard.press("PageUp");
    await expect
      .poll(async () => {
        const b = await bottomBtn.boundingBox();
        return b ? b.y : bottomCentered.y;
      })
      .toBeGreaterThan(bottomCentered.y + 20);

    // 9. Idle outer-page scroll/offset realigns overlay without waking egui
    const incBeforeScroll = await incBtn.boundingBox();
    expect(incBeforeScroll).not.toBeNull();
    await page.evaluate(() => {
      const canvas = document.getElementById("the_canvas_id");
      if (canvas) canvas.style.marginTop = "120px";
      window.dispatchEvent(new Event("scroll"));
    });
    await expect
      .poll(async () => {
        const b = await incBtn.boundingBox();
        return b ? b.y - incBeforeScroll.y : 0;
      })
      .toBeGreaterThan(100);
    await page.evaluate(() => {
      const canvas = document.getElementById("the_canvas_id");
      if (canvas) canvas.style.marginTop = "0px";
      window.dispatchEvent(new Event("scroll"));
    });
    await expect
      .poll(async () => {
        const b = await incBtn.boundingBox();
        return b ? Math.abs(b.y - incBeforeScroll.y) : 999;
      })
      .toBeLessThan(2);

    // 10. Zoomed coordinate alignment with real mouse click on <canvas>
    const boxBefore = await incBtn.boundingBox();
    expect(boxBefore).not.toBeNull();

    await clickWithMouse(page, overlay.getByRole("button", { name: "Zoom 1.5x" }));

    await expect
      .poll(async () => {
        const b = await incBtn.boundingBox();
        return b ? b.width / boxBefore.width : 0;
      })
      .toBeGreaterThan(1.4);

    const boxAfter = await incBtn.boundingBox();
    expect(boxAfter).not.toBeNull();
    await page.mouse.click(boxAfter.x + boxAfter.width / 2, boxAfter.y + boxAfter.height / 2);
    await expect(overlay.getByText("Button clicked 2 times")).toBeAttached();
    const activeInsideOverlay = await overlay.evaluate((el) => el.contains(document.activeElement));
    expect(activeInsideOverlay).toBe(false);

    expect(errors).toEqual([]);
  });

  test("keyboard Enter/Space opens a dialog, keeps focus inside it, traps Tab, and restores focus on Escape", async ({
    page,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const trigger = overlay.getByRole("button", { name: "Open dialog" });
    const modal = overlay.getByRole("alertdialog", { name: "Confirmation dialog" });
    const closeBtn = overlay.getByRole("button", { name: "Close dialog" });
    const incBtn = overlay.getByRole("button", { name: "Increment counter" });

    for (const key of ["Enter", "Space"]) {
      await trigger.focus();
      await expect(trigger).toBeFocused();
      await page.keyboard.press(key);

      // Focus must move into the dialog instead of falling back to document.body.
      await expect(modal).toBeAttached();
      await expect(closeBtn).toBeFocused();
      expect(await incBtn.evaluate((el) => el.closest("[inert]") !== null)).toBe(true);

      // Tab walks Close -> Cancel -> Confirm and wraps inside the dialog; Shift+Tab walks back.
      await page.keyboard.press("Tab");
      await expect(overlay.getByRole("button", { name: "Cancel" })).toBeFocused();
      await page.keyboard.press("Tab");
      await expect(overlay.getByRole("button", { name: "Confirm action" })).toBeFocused();
      await page.keyboard.press("Tab");
      await expect(closeBtn).toBeFocused();
      await page.keyboard.press("Shift+Tab");
      await expect(overlay.getByRole("button", { name: "Confirm action" })).toBeFocused();

      // Escape closes the dialog, returns focus to the opener, and clears the inert background.
      await page.keyboard.press("Escape");
      await expect(modal).toHaveCount(0);
      await expect(trigger).toBeFocused();
      expect(await incBtn.evaluate((el) => el.closest("[inert]") !== null)).toBe(false);
    }

    expect(errors).toEqual([]);
  });

  test("text edits do not rewrite the accessible name, so Backspace is silent once the field is empty", async ({
    page,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const noteBox = overlay.getByRole("textbox", { name: "Note:" });
    await clickWithMouse(page, overlay.getByRole("button", { name: "Clear note" }));
    await expect(noteBox).toHaveValue("");

    await noteBox.focus();
    await page.evaluate(() => {
      window.__inputAttrMutations = [];
      const input = document.querySelector(
        '[data-egui-accesskit="true"] input[aria-label="Note:"]'
      );
      window.__noteInput = input;
      const observer = new MutationObserver((records) => {
        for (const record of records) {
          if (record.target === input) {
            window.__inputAttrMutations.push(record.attributeName);
          }
        }
      });
      observer.observe(document.querySelector('[data-egui-accesskit="true"]'), {
        attributes: true,
        subtree: true,
      });
      window.__noteObserver = observer;
    });

    await page.keyboard.type("ab");
    await expect(noteBox).toHaveValue("ab");
    await page.keyboard.press("Backspace");
    await expect(noteBox).toHaveValue("a");
    await page.keyboard.press("Backspace");
    await expect(noteBox).toHaveValue("");
    await page.keyboard.press("Backspace");
    await expect(noteBox).toHaveValue("");
    await settleFrames(page);

    const mutations = await page.evaluate(() => {
      window.__noteObserver.disconnect();
      return window.__inputAttrMutations;
    });
    expect(mutations).toEqual([]);

    expect(errors).toEqual([]);
  });

  test("keyboard edits inside a masked password reach egui at the caret", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const pwBox = overlay.getByLabel("Password:");
    await expect(pwBox).toBeAttached({ timeout: 15000 });

    // The demo shows a position-sensitive checksum, so a wrong edit position is visible
    // without revealing the password.
    const checksum = (s) => [...s].reduce((sum, ch, i) => sum + (i + 1) * ch.codePointAt(0), 0);
    const expectSecret = async (secret) => {
      await expect(overlay.getByText(`Secret checksum: ${checksum(secret)}`)).toBeAttached();
      await expect(pwBox).toHaveValue("*".repeat([...secret].length));
    };
    const select = (start, end = start) =>
      pwBox.evaluate(
        (el, [s, e]) => {
          el.focus();
          el.setSelectionRange(s, e);
        },
        [start, end]
      );

    await expectSecret("s3cr3t");
    // `*` typed after the first character, inside a run of `*` masks.
    await select(1);
    await page.keyboard.type("*");
    await expectSecret("s*3cr3t");
    // An emoji at the end, then replaced by another emoji through a selection.
    await select(7);
    await page.keyboard.type("\u{1F600}");
    await expectSecret("s*3cr3t\u{1F600}");
    await select(7, 8);
    await page.keyboard.type("\u{1F601}");
    await expectSecret("s*3cr3t\u{1F601}");
    // Backspace in the middle removes the `*` typed earlier.
    await select(2);
    await page.keyboard.press("Backspace");
    await expectSecret("s3cr3t\u{1F601}");

    expect(errors).toEqual([]);
  });

  test("password field exposes one mask glyph per character and never plaintext", async ({
    page,
    browserName,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const pwBox = overlay.getByLabel("Password:");
    await expect(pwBox).toHaveAttribute("type", "password");
    // Mirroring the masked value must not move focus into the field (WebKit focuses an input on
    // `setSelectionRange` when nothing else has focus).
    await settleFrames(page);
    await expect(pwBox).not.toBeFocused();
    const domValue = await pwBox.inputValue();
    expect(domValue).toMatch(/^\*+$/);
    expect(domValue.length).toBe(6);

    if (browserName === "chromium") {
      // Chromium exposes the masked value to assistive tech; each mask glyph must map to exactly one
      // character (multi-byte bullets used to surface as three glyphs per character).
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Accessibility.enable");
      const { nodes } = await cdp.send("Accessibility.getFullAXTree");
      const pwNode = nodes.find(
        (n) => n.role?.value === "textbox" && n.name?.value === "Password:"
      );
      expect(pwNode).toBeTruthy();
      expect(pwNode.value?.value?.length).toBe(6);
      expect(pwNode.value?.value).toMatch(/^\u2022+$/);
    }

    expect(errors).toEqual([]);
  });

  test("aria-autocomplete is mirrored only when the application sets it", async ({ page }) => {
    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const searchBox = overlay.getByRole("textbox", { name: "Search:" });
    await expect(searchBox).toHaveAttribute("aria-autocomplete", "list");
    await expect(overlay.locator("[aria-autocomplete]")).toHaveCount(1);
    expect(
      await overlay
        .getByRole("textbox", { name: "Note:" })
        .evaluate((el) => el.hasAttribute("aria-autocomplete"))
    ).toBe(false);
  });

  test("real pointer clicks reach egui through the transparent overlay", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    const box = await incBtn.boundingBox();
    expect(box).not.toBeNull();
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect(overlay.getByText("Button clicked 1 times")).toBeAttached();

    const notifyCheckbox = overlay.getByRole("checkbox", { name: "Enable notifications" });
    const checkBox = await notifyCheckbox.boundingBox();
    expect(checkBox).not.toBeNull();
    await page.mouse.click(checkBox.x + checkBox.width / 2, checkBox.y + checkBox.height / 2);
    await expect(notifyCheckbox).toHaveAttribute("aria-checked", "true");

    expect(errors).toEqual([]);
  });

  test("Space toggles a checkbox and opens a combobox from the keyboard", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const notifyCheckbox = overlay.getByRole("checkbox", { name: "Enable notifications" });
    await notifyCheckbox.focus();
    await page.keyboard.press("Space");
    await expect(notifyCheckbox).toHaveAttribute("aria-checked", "true");
    await page.keyboard.press("Space");
    await expect(notifyCheckbox).toHaveAttribute("aria-checked", "false");

    const themeCombo = overlay.getByRole("combobox", { name: "Theme" });
    await themeCombo.focus();
    await page.keyboard.press("Space");
    await expect(themeCombo).toHaveAttribute("aria-expanded", "true");
    await expect(overlay.getByRole("option", { name: "Light" })).toBeAttached();

    expect(errors).toEqual([]);
  });

  test("a dialog opened with the pointer leaves DOM focus on the canvas", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const trigger = overlay.getByRole("button", { name: "Open dialog" });
    const box = await trigger.boundingBox();
    expect(box).not.toBeNull();
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect(overlay.getByRole("alertdialog", { name: "Confirmation dialog" })).toBeAttached();

    const activeTag = await page.evaluate(() => document.activeElement?.tagName);
    expect(activeTag).toBe("CANVAS");
    expect(errors).toEqual([]);
  });

  test("keyboard dialog results are reported back to the app", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const trigger = overlay.getByRole("button", { name: "Open dialog" });
    await trigger.focus();
    await page.keyboard.press("Enter");
    const cancel = overlay.getByRole("button", { name: "Cancel" });
    // egui mirrors the dialog controls as disabled for a short time after the modal opens; a disabled
    // button ignores focus, so wait until it is enabled before focusing it.
    await expect(cancel).toBeEnabled();
    await cancel.focus();
    // Assert focus before the key press so a lost focus is reported as such, not as a missing result.
    await expect(cancel).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(overlay.getByText("Last dialog result: dismissed")).toBeAttached();
    await expect(trigger).toBeFocused();

    await trigger.focus();
    await page.keyboard.press("Space");
    const confirm = overlay.getByRole("button", { name: "Confirm action" });
    await expect(confirm).toBeEnabled();
    await confirm.focus();
    await expect(confirm).toBeFocused();
    await page.keyboard.press("Space");
    await expect(overlay.getByText("Last dialog result: confirmed")).toBeAttached();

    expect(errors).toEqual([]);
  });

  test("a DOM text selection made on focus survives egui moving its cursor to the end", async ({
    page,
  }) => {
    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const noteBox = overlay.getByRole("textbox", { name: "Note:" });
    await expect(noteBox).toBeAttached({ timeout: 15000 });

    // Move focus in from another mirrored control, select all, then let egui run. egui puts its
    // cursor at the end on focus; the bridge must keep the DOM selection, not write that back.
    const lost = await noteBox.evaluate(async (el) => {
      const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
      const slider = document.querySelector('[data-egui-accesskit="true"] input[type=range]');
      let lost = 0;
      for (let trial = 0; trial < 8; trial++) {
        slider.focus();
        for (let i = 0; i < 3; i++) await frame();
        el.focus();
        el.setSelectionRange(0, el.value.length);
        for (let i = 0; i < 6; i++) await frame();
        if (el.selectionStart !== 0 || el.selectionEnd !== el.value.length) lost++;
      }
      return lost;
    });
    expect(lost).toBe(0);
  });

  test("controls are mirrored at their real position on a high-density display", async ({
    browser,
  }) => {
    // At a device pixel ratio of 2 egui reports bounds in device pixels, so the overlay's
    // transform scales by 0.5. A real click at a mirrored control's centre must reach egui.
    const context = await browser.newContext({ deviceScaleFactor: 2 });
    const page = await context.newPage();
    const errors = [];
    collectErrors(page, errors);
    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    await expect(incBtn).toBeAttached({ timeout: 15000 });
    // The scale follows devicePixelRatio, as eframe's pointer mapping does, even where DPR
    // emulation leaves the canvas buffer at its CSS size.
    const display = await page.evaluate(() => ({
      dpr: window.devicePixelRatio,
      transform: document.querySelector('[data-egui-accesskit="true"]').style.transform,
    }));
    expect(display.dpr).toBe(2);
    expect(display.transform).toMatch(/^scale\(0\.5(, 0\.5)?\)$/);

    await clickWithMouse(page, incBtn);
    await expect(overlay.getByText("Button clicked 1 times")).toBeAttached();
    const notify = overlay.getByRole("checkbox", { name: "Enable notifications" });
    await clickWithMouse(page, notify);
    await expect(notify).toHaveAttribute("aria-checked", "true");
    expect(errors).toEqual([]);
    await context.close();
  });

  test("controls stay aligned when the host page pads the canvas", async ({ page }) => {
    // egui draws into the canvas content box, which starts after the padding, and eframe maps
    // pointers from there too. The mirror must start at the same place. Under content-box
    // sizing the padding resizes only the border box; under border-box only the content box.
    const errors = [];
    collectErrors(page, errors);
    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    await expect(incBtn).toBeAttached({ timeout: 15000 });
    const mirrorOffset = () =>
      page.evaluate(() => {
        const canvas = document.getElementById("the_canvas_id").getBoundingClientRect();
        const mirror = document
          .querySelector('[data-egui-accesskit="true"]')
          .getBoundingClientRect();
        return [Math.round(mirror.left - canvas.left), Math.round(mirror.top - canvas.top)];
      });

    const cases = [
      ["content-box", "36px 0 0 48px", [48, 36]],
      // Same total padding, so neither box moves or resizes: only the content box does.
      ["content-box", "0 0 36px 48px", [48, 0]],
      ["border-box", "20px 0 0 30px", [30, 20]],
    ];
    for (const [i, [sizing, padding, offset]] of cases.entries()) {
      await page.evaluate(
        ([sizing, padding]) => {
          const canvas = document.getElementById("the_canvas_id");
          canvas.style.boxSizing = sizing;
          canvas.style.padding = padding;
        },
        [sizing, padding]
      );
      await expect.poll(mirrorOffset).toEqual(offset);
      await clickWithMouse(page, incBtn);
      await expect(overlay.getByText(`Button clicked ${i + 1} times`)).toBeAttached();
    }
    expect(errors).toEqual([]);
  });

  test("controls stay aligned when the host page moves the canvas without resizing it", async ({
    page,
  }) => {
    // A margin change moves the canvas but resizes neither the canvas nor the document, so no
    // resize, scroll or ResizeObserver event fires.
    const errors = [];
    collectErrors(page, errors);
    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    await expect(incBtn).toBeAttached({ timeout: 15000 });
    const mirrorOffset = () =>
      page.evaluate(() => {
        const canvas = document.getElementById("the_canvas_id").getBoundingClientRect();
        const mirror = document
          .querySelector('[data-egui-accesskit="true"]')
          .getBoundingClientRect();
        return [Math.round(mirror.left - canvas.left), Math.round(mirror.top - canvas.top)];
      });

    await page.evaluate(() => {
      document.getElementById("the_canvas_id").style.margin = "30px 0 0 40px";
    });
    await expect.poll(mirrorOffset).toEqual([0, 0]);
    await clickWithMouse(page, incBtn);
    await expect(overlay.getByText("Button clicked 1 times")).toBeAttached();
    expect(errors).toEqual([]);
  });

  test("controls stay aligned inside a transformed ancestor", async ({ page }) => {
    // A transform on an ancestor makes it the containing block of the fixed-position overlay,
    // so viewport coordinates alone would offset the overlay by the ancestor's position.
    const errors = [];
    collectErrors(page, errors);
    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    await expect(incBtn).toBeAttached({ timeout: 15000 });
    await page.evaluate(() => {
      document.body.style.margin = "30px 0 0 40px";
      document.body.style.transform = "translate(0)";
    });
    await expect
      .poll(() =>
        page.evaluate(() => {
          const canvas = document.getElementById("the_canvas_id").getBoundingClientRect();
          const mirror = document
            .querySelector('[data-egui-accesskit="true"]')
            .getBoundingClientRect();
          return [Math.round(mirror.left - canvas.left), Math.round(mirror.top - canvas.top)];
        })
      )
      .toEqual([0, 0]);
    await clickWithMouse(page, incBtn);
    await expect(overlay.getByText("Button clicked 1 times")).toBeAttached();
    expect(errors).toEqual([]);
  });

  for (const dpr of [1, 2]) {
    test(`random host layout changes keep the overlay on the canvas content box (DPR ${dpr})`, async ({
      browser,
    }) => {
      // Padding, border, margin, box-sizing, an ancestor transform or zoom and viewport changes in
      // random order. After each, with one egui frame, the overlay must cover the content box.
      test.setTimeout(120000);
      const context = await browser.newContext({ deviceScaleFactor: dpr });
      const page = await context.newPage();
      const errors = [];
      collectErrors(page, errors);
      await page.goto("/");
      const overlay = page.locator('[data-egui-accesskit="true"]');
      await expect(overlay.getByRole("button", { name: "Increment counter" })).toBeAttached({
        timeout: 15000,
      });
      let seed = Number(process.env.FUZZ_SEED ?? 12345);
      const rnd = (n) => {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        return seed % n;
      };
      const px = () => `${rnd(5) * 7}px`;
      const ops = [
        () => ["canvas", "padding", `${px()} ${px()} ${px()} ${px()}`],
        () => ["canvas", "border", rnd(2) ? `${rnd(4) * 3}px solid red` : "0"],
        () => ["canvas", "margin", `${px()} 0 0 ${px()}`],
        () => ["canvas", "boxSizing", rnd(2) ? "border-box" : "content-box"],
        () => ["body", "transform", rnd(2) ? "translate(0)" : "none"],
        () => ["body", "zoom", ["1", "1.25", "0.8"][rnd(3)]],
        () => ["body", "margin", `${px()} 0 0 ${px()}`],
        () => ["viewport", "", [900 + rnd(4) * 60, 600 + rnd(4) * 40]],
      ];
      const mismatch = () =>
        page.evaluate(() => {
          const canvas = document.getElementById("the_canvas_id");
          const style = getComputedStyle(canvas);
          const r = canvas.getBoundingClientRect();
          // Computed lengths are unzoomed; an ancestor's CSS zoom scales them on screen.
          const zoom = r.width / canvas.offsetWidth;
          const px = (name) => (parseFloat(style[name]) || 0) * zoom;
          const want = [
            r.left + px("borderLeftWidth") + px("paddingLeft"),
            r.top + px("borderTopWidth") + px("paddingTop"),
            canvas.clientWidth * zoom - px("paddingLeft") - px("paddingRight"),
            canvas.clientHeight * zoom - px("paddingTop") - px("paddingBottom"),
          ];
          const o = document.querySelector('[data-egui-accesskit="true"]').getBoundingClientRect();
          const got = [o.left, o.top, o.width, o.height];
          return got.every((g, i) => Math.abs(g - want[i]) < 1.01)
            ? ""
            : `want ${want.map(Math.round)} got ${got.map(Math.round)}`;
        });
      for (let step = 0; step < 40; step++) {
        const [target, prop, value] = ops[rnd(ops.length)]();
        if (target === "viewport") {
          await page.setViewportSize({ width: value[0], height: value[1] });
        } else {
          await page.evaluate(
            ([target, prop, value]) => {
              const el =
                target === "body" ? document.body : document.getElementById("the_canvas_id");
              el.style[prop] = value;
            },
            [target, prop, value]
          );
        }
        // A clipped canvas can move without changing what the IntersectionObserver sees; the
        // bridge then catches the move on egui's next frame, which a pointer move requests.
        await page.mouse.move(300 + rnd(200), 300 + rnd(100));
        await expect
          .poll(mismatch, { message: `step ${step}: ${target}.${prop} = ${value}` })
          .toBe("");
      }
      expect(errors).toEqual([]);
      await context.close();
    });
  }

  test("controls stay aligned under an ancestor's CSS zoom", async ({ page }) => {
    // An ancestor's zoom multiplies the overlay's own left, top, size and transform, so the
    // overlay would be scaled twice if it only used on-screen coordinates.
    const errors = [];
    collectErrors(page, errors);
    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    await expect(incBtn).toBeAttached({ timeout: 15000 });
    const geometry = () =>
      page.evaluate(() => {
        const c = document.getElementById("the_canvas_id").getBoundingClientRect();
        const o = document.querySelector('[data-egui-accesskit="true"]').getBoundingClientRect();
        return [o.left - c.left, o.top - c.top, o.width - c.width, o.height - c.height].map(
          Math.round
        );
      });
    for (const [i, zoom] of ["1.5", "0.8"].entries()) {
      await page.evaluate((zoom) => {
        document.body.style.zoom = zoom;
        document.body.style.marginLeft = "20px";
      }, zoom);
      await expect.poll(geometry).toEqual([0, 0, 0, 0]);
      await clickWithMouse(page, incBtn);
      await expect(overlay.getByText(`Button clicked ${i + 1} times`)).toBeAttached();
    }
    expect(errors).toEqual([]);
  });

  test("controls inside an egui::Window are mirrored at their real position", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/?window=1");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const windowBtn = overlay.getByRole("button", { name: "Window action" });
    await expect(windowBtn).toBeAttached({ timeout: 15000 });

    // The window mirrors as a positioned region with bounds. If its offset were applied twice,
    // the mirrored button would sit away from egui's button and this click would miss it.
    await clickWithMouse(page, windowBtn);
    await expect(overlay.getByText("Window clicked 1 times")).toBeAttached();
    expect(errors).toEqual([]);
  });

  test("the mirror tracks canvas geometry after a viewport resize", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    await page.setViewportSize({ width: 820, height: 640 });
    await expect
      .poll(async () =>
        page.evaluate(() => {
          const canvas = document.getElementById("the_canvas_id").getBoundingClientRect();
          const mirror = document
            .querySelector('[data-egui-accesskit="true"]')
            .getBoundingClientRect();
          return [
            Math.abs(canvas.left - mirror.left),
            Math.abs(canvas.top - mirror.top),
            Math.abs(canvas.width - mirror.width),
            Math.abs(canvas.height - mirror.height),
          ].every((delta) => delta < 1);
        })
      )
      .toBe(true);

    const incBox = await overlay.getByRole("button", { name: "Increment counter" }).boundingBox();
    expect(incBox).not.toBeNull();
    expect(incBox.x).toBeGreaterThanOrEqual(0);
    expect(errors).toEqual([]);
  });

  test("WebAccessKitPlugin::teardown removes the mirror and it is not re-mounted", async ({
    page,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });
    await page.addInitScript(() => {
      window.__mirrorMounted = false;
      new MutationObserver(() => {
        if (document.querySelector('[data-egui-accesskit="true"]')) window.__mirrorMounted = true;
      }).observe(document, { childList: true, subtree: true });
    });

    await page.goto("/?teardown=1");
    await expect.poll(() => page.evaluate(() => window.__mirrorMounted)).toBe(true);
    await expect(page.locator('[data-egui-accesskit="true"]')).toHaveCount(0, { timeout: 15000 });

    // The canvas keeps rendering, and nothing re-mounts the mirror afterwards.
    await expect(page.locator("#the_canvas_id")).toBeVisible();
    await settleFrames(page);
    await page.waitForFunction(() => document.readyState === "complete");
    await expect(page.locator('[data-egui-accesskit="true"]')).toHaveCount(0);
    expect(errors).toEqual([]);
  });

  test("?bridge=off mounts no mirror while the canvas still renders", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });
    await page.addInitScript(() => {
      window.__mirrorMounted = false;
      new MutationObserver(() => {
        if (document.querySelector('[data-egui-accesskit="true"]')) window.__mirrorMounted = true;
      }).observe(document, { childList: true, subtree: true });
    });

    await page.goto("/?bridge=off");
    await expect(page.locator("#the_canvas_id")).toBeVisible();
    await page.waitForLoadState("networkidle");
    await settleFrames(page);
    // No mirror may appear within a bounded wait after the app has loaded.
    await page.waitForTimeout(1500);

    expect(await page.evaluate(() => window.__mirrorMounted)).toBe(false);
    await expect(page.locator('[data-egui-accesskit="true"]')).toHaveCount(0);
    expect(errors).toEqual([]);
  });

  test("the mirror toggle button reloads the page with the bridge disabled", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    await overlay
      .getByRole("button", { name: "Turn screen reader mirror off" })
      .evaluate((el) => el.click());
    await page.waitForURL(/bridge=off/, { timeout: 15000 });
    await page.waitForLoadState("networkidle");
    await page.waitForTimeout(1500);
    await expect(page.locator('[data-egui-accesskit="true"]')).toHaveCount(0);
    await expect(page.locator("#the_canvas_id")).toBeVisible();
    expect(errors).toEqual([]);
  });

  test("changing a heading level recreates only that element and keeps focus on the control", async ({
    page,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const heading = overlay.getByRole("heading", { name: "Section heading (level 2)", level: 2 });
    await expect(heading).toBeAttached();
    const changeBtn = overlay.getByRole("button", { name: "Change section heading level" });
    await changeBtn.focus();
    await page.keyboard.press("Enter");

    const heading3 = overlay.getByRole("heading", { name: "Section heading (level 3)", level: 3 });
    await expect(heading3).toBeAttached();
    await expect(heading3).toHaveJSProperty("tagName", "H3");
    // Recreating the heading must not move focus: the control that changed it keeps it.
    await expect(changeBtn).toBeFocused();
    expect(errors).toEqual([]);
  });

  // egui reports its root as focused once the focused widget is gone, so focus goes to the root
  // region. From there, Tab and Shift+Tab reach the first and last control, as egui gives them
  // with nothing focused. With `egui-focus-recovery` (`recover`), egui itself moves focus to the
  // next control, and the bridge follows it there.
  for (const [control, recover, modal, afterLoss, afterTab, afterShiftTab] of [
    ["Dismiss", false, false, "root", "Before", "note"],
    // Inside a modal dialog, the dialog stands in for the root, and focus never leaves it.
    ["Dismiss", false, true, "dialog", "Before", "note"],
    // egui drops focus from a disabled widget as from a removed one.
    ["Disable me", false, false, "root", "Before", "note"],
    ["Dismiss", true, false, "After", "Disable me", "Before"],
    ["Dismiss", true, true, "After", "Disable me", "Before"],
    ["Disable me", true, false, "Last", "note", "After"],
  ]) {
    test(`focus follows egui to ${recover ? "the next control (egui-focus-recovery)" : "the root"} when the focused control is ${control === "Dismiss" ? "removed" : "disabled"}${modal ? " in a dialog" : ""}`, async ({
      page,
    }) => {
      const errors = [];
      page.on("pageerror", (err) => errors.push(err.message));

      const overlay = page.locator('[data-egui-accesskit="true"]');
      const target = overlay.getByRole("button", { name: control });
      const focused = () =>
        page.evaluate(() => {
          const a = document.activeElement;
          if (!a || a === document.body) return "body";
          const root = document.querySelector('[data-egui-accesskit="true"]').firstElementChild;
          if (a === root) return "root";
          if (a.hasAttribute("data-ak-top-modal")) return "dialog";
          return a.getAttribute("aria-label") || (a.tagName === "INPUT" ? "note" : a.tagName);
        });

      for (const [key, expected] of [
        ["Tab", afterTab],
        ["Shift+Tab", afterShiftTab],
      ]) {
        await page.goto(`/?dismiss=1${recover ? "&recover=1" : ""}${modal ? "&modal=1" : ""}`);
        await expect(target).toBeAttached({ timeout: 15000 });
        // egui reports its root as focused while no widget is; that must not make it a Tab stop.
        await expect(overlay.locator('[tabindex="0"]')).toHaveCount(0);
        await target.focus();
        await page.keyboard.press("Enter");
        if (control === "Dismiss") await expect(target).toHaveCount(0);
        else await expect(target).toBeDisabled();
        await expect.poll(focused).toBe(afterLoss);
        await page.keyboard.press(key);
        await expect.poll(focused).toBe(expected);
        await expect(overlay.locator("[data-ak-placeholder]")).toHaveCount(0);
      }
      expect(errors).toEqual([]);
    });
  }

  test("axe-core finds no violations after the demo's stateful controls change", async ({
    page,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay).toBeAttached({ timeout: 15000 });

    const scan = async () =>
      new AxeBuilder({ page })
        .include('[data-egui-accesskit="true"]')
        .disableRules(["color-contrast"])
        .analyze();

    // Section heading changed to level 3.
    await overlay.getByRole("button", { name: "Change section heading level" }).focus();
    await page.keyboard.press("Enter");
    await expect(
      overlay.getByRole("heading", { name: "Section heading (level 3)", level: 3 })
    ).toBeAttached();
    expect((await scan()).violations).toEqual([]);

    // Search (explicit autocomplete) with text typed in.
    const searchBox = overlay.getByRole("textbox", { name: "Search:" });
    await searchBox.focus();
    await page.keyboard.type("egui");
    await expect(searchBox).toHaveValue("egui");
    expect((await scan()).violations).toEqual([]);

    // Password field with a value.
    await overlay.getByLabel("Password:").focus();
    expect((await scan()).violations).toEqual([]);

    // Dialog answered with Confirm.
    await clickWithMouse(page, overlay.getByRole("button", { name: "Open dialog" }));
    await overlay.getByRole("button", { name: "Confirm action" }).focus();
    await page.keyboard.press("Enter");
    await expect(overlay.getByText("Last dialog result: confirmed")).toBeAttached();
    expect((await scan()).violations).toEqual([]);

    expect(errors).toEqual([]);
  });

  test("supports Shadow DOM via WebAccessKitPlugin::from_canvas", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/?shadow=1");

    const shadowOverlay = page.locator('#shadow-host [data-egui-accesskit="true"]');
    await expect(shadowOverlay).toBeAttached({ timeout: 15000 });

    const domPlacement = await page.evaluate(() => {
      const host = document.getElementById("shadow-host");
      const root = host?.shadowRoot;
      return {
        lightDomOverlay: document.querySelector('[data-egui-accesskit="true"]') !== null,
        shadowHasCanvas: root?.querySelector("#the_canvas_id") !== null,
        shadowHasOverlay: root?.querySelector('[data-egui-accesskit="true"]') !== null,
      };
    });
    expect(domPlacement).toEqual({
      lightDomOverlay: false,
      shadowHasCanvas: true,
      shadowHasOverlay: true,
    });

    await shadowOverlay
      .getByRole("button", { name: "Increment counter" })
      .evaluate((el) => el.click());
    await expect(shadowOverlay.getByText("Button clicked 1 times")).toBeAttached();

    const noteBox = shadowOverlay.getByRole("textbox", { name: "Note:" });
    await noteBox.evaluate((el) => {
      el.focus();
      el.setSelectionRange(0, el.value.length);
    });
    // Typing must replace the whole value. Wait until the selection is really full, and still
    // full after two frames, so a late selection update from the bridge cannot be typed over.
    const fullSelection = () =>
      shadowOverlay.getByRole("textbox", { name: "Note:" }).evaluate((el) => {
        const length = el.value.length;
        return el.selectionStart === 0 && el.selectionEnd === length;
      });
    await expect.poll(fullSelection).toBe(true);
    await settleFrames(page);
    expect(await fullSelection()).toBe(true);
    await page.keyboard.type("!shadow");
    await expect(shadowOverlay.getByText("Warning banner")).toBeAttached();
    const activeInShadow = await noteBox.evaluate((el) => {
      const host = document.getElementById("shadow-host");
      return host?.shadowRoot?.activeElement === el;
    });
    expect(activeInShadow).toBe(true);

    expect(errors).toEqual([]);
  });

  test("keyboard focus on the lazy activation button moves into the mirror instead of document.body", async ({
    page,
  }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/?lazy=1");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    const activateBtn = overlay.locator("[data-egui-accesskit-activate]");
    await expect(activateBtn).toBeAttached({ timeout: 15000 });

    // Focusing the activation button activates the mirror and removes that button.
    await activateBtn.focus();
    await expect(activateBtn).toHaveCount(0);
    await expect(overlay.getByRole("button", { name: "Increment counter" })).toBeAttached({
      timeout: 15000,
    });

    await expect
      .poll(() =>
        page.evaluate(() => {
          const overlayEl = document.querySelector('[data-egui-accesskit="true"]');
          return overlayEl !== null && overlayEl.contains(document.activeElement);
        })
      )
      .toBe(true);
    expect(errors).toEqual([]);
  });

  test("supports lazy activation via WebAccessKitPlugin::new_lazy", async ({ page }) => {
    const errors = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.goto("/?lazy=1");

    const overlay = page.locator('[data-egui-accesskit="true"]');
    const activateBtn = overlay.locator("[data-egui-accesskit-activate]");
    await expect(activateBtn).toBeAttached({ timeout: 15000 });
    await expect(overlay.getByRole("button", { name: "Increment counter" })).toHaveCount(0);

    // The activation control is a 1px, pointer-events:none element meant for assistive technology.
    // Sighted mouse users cannot reach it, so this test activates it through the DOM on purpose.
    await activateBtn.evaluate((el) => el.click());
    await expect(activateBtn).toHaveCount(0);

    const incBtn = overlay.getByRole("button", { name: "Increment counter" });
    await expect(incBtn).toBeAttached({ timeout: 15000 });
    await clickWithMouse(page, incBtn);
    await expect(overlay.getByText("Button clicked 1 times")).toBeAttached();

    expect(errors).toEqual([]);
  });
  test("incremental DOM updates match a fresh build across random UI changes", async ({
    browser,
  }) => {
    // A canonical, style-free snapshot of the mirror: structure, tags, roles, ARIA state, text.
    const snapshot = (page) =>
      page.evaluate(() => {
        const ATTRS = [
          "role",
          "aria-label",
          "aria-checked",
          "aria-pressed",
          "aria-selected",
          "aria-expanded",
          "aria-controls",
          "aria-level",
          "aria-disabled",
          "aria-modal",
          "href",
          "type",
          "disabled",
          "tabindex",
          "data-accesskit-id",
        ];
        const walk = (el) => {
          const out = { tag: el.tagName };
          for (const name of ATTRS) if (el.hasAttribute(name)) out[name] = el.getAttribute(name);
          const text = [...el.childNodes]
            .filter((n) => n.nodeType === Node.TEXT_NODE)
            .map((n) => n.textContent)
            .join("");
          if (text) out.text = text;
          if (el.type === "checkbox" || el.type === "radio") out.checked = el.checked;
          const children = [...el.children].filter((c) => c.hasAttribute("data-accesskit-id"));
          if (children.length) out.children = children.map(walk);
          return out;
        };
        const root = document.querySelector('[data-egui-accesskit="true"]');
        return [...root.children].filter((c) => c.hasAttribute("data-accesskit-id")).map(walk);
      });
    const showStep = async (page, step) => {
      const overlay = page.locator('[data-egui-accesskit="true"]');
      await expect(overlay.getByText(`Fuzz step ${step}`, { exact: true })).toBeAttached({
        timeout: 15000,
      });
      // Let egui's multi-pass layout settle before reading the mirror.
      for (let i = 0; i < 4; i++) await settleFrames(page);
    };

    const errors = [];
    const incremental = await browser.newPage();
    collectErrors(incremental, errors);
    await incremental.goto("/?fuzz=1#step=0");
    await showStep(incremental, 0);
    let step = 0;
    // FUZZ_CHECKPOINTS="10,50,200" runs a longer sequence locally.
    const checkpoints = (process.env.FUZZ_CHECKPOINTS ?? "6,14,23,35,48,62,77")
      .split(",")
      .map(Number);
    test.setTimeout(Math.max(240_000, Math.max(...checkpoints) * 3_000));
    for (const checkpoint of checkpoints) {
      while (step < checkpoint) {
        step += 1;
        await incremental.evaluate((s) => {
          location.hash = `step=${s}`;
        }, step);
        await showStep(incremental, step);
        expect(await mirrorProblems(incremental), `step ${step}`).toEqual([]);
      }
      const fresh = await browser.newPage();
      collectErrors(fresh, errors);
      await fresh.goto(`/?fuzz=1&step=${checkpoint}`);
      await showStep(fresh, checkpoint);
      expect(await snapshot(incremental), `step ${checkpoint}`).toEqual(await snapshot(fresh));
      await fresh.close();
    }
    await incremental.close();
    expect(errors).toEqual([]);
  });

  test("random keyboard interaction keeps the mirror consistent", async ({ page, context }) => {
    // FUZZ_ACTIONS=1000 runs a longer sequence locally.
    const actions = Number(process.env.FUZZ_ACTIONS ?? 120);
    test.setTimeout(Math.max(120_000, actions * 1_500));
    const errors = [];
    collectErrors(page, errors);
    // Links in the fuzz UI open in a new tab; never leave the page under test.
    await context.route("https://example.com/**", (route) => route.abort());
    context.on("page", (popup) => popup.close());

    await page.goto("/?fuzz=1#step=0");
    const overlay = page.locator('[data-egui-accesskit="true"]');
    await expect(overlay.getByText("Fuzz step 0", { exact: true })).toBeAttached({
      timeout: 15000,
    });

    // FUZZ_SEED varies the key sequence for an independent run.
    let seed = Number(process.env.FUZZ_SEED ?? 0x2468ace1) >>> 0;
    const next = (bound) => {
      seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
      return seed % bound;
    };
    const keys = [
      "Tab",
      "Shift+Tab",
      "Space",
      "Enter",
      "ArrowDown",
      "ArrowUp",
      "ArrowRight",
      "x",
      "Backspace",
      "Escape",
    ];
    let step = 0;
    for (let i = 0; i < actions; i++) {
      if (next(4) === 0) {
        step += 1;
        await page.evaluate((s) => {
          location.hash = `step=${s}`;
        }, step);
      }
      // Like a screen reader moving its cursor, sometimes jump to a random mirrored control.
      if (next(5) === 0) {
        await page.evaluate((pick) => {
          const controls = document.querySelectorAll('[data-egui-accesskit="true"] [data-ak-kind]');
          controls[pick % Math.max(controls.length, 1)]?.focus();
        }, next(1000));
      }
      const key = keys[next(keys.length)];
      await page.keyboard.press(key);
      for (let f = 0; f < 3; f++) await settleFrames(page);
      const where = `action ${i} (${key}, step ${step})`;
      expect(await mirrorProblems(page), where).toEqual([]);
      const staleFocus = await page.evaluate(
        () => document.activeElement !== null && !document.activeElement.isConnected
      );
      expect(staleFocus, `${where}: focus left on a removed element`).toBe(false);
      const unusableFocus = await page.evaluate(() => {
        const a = document.activeElement;
        if (!a?.closest('[data-egui-accesskit="true"]')) return null;
        if (a.disabled || a.closest("[inert]")) return a.id;
        return null;
      });
      expect(unusableFocus, `${where}: focus left on a disabled or inert element`).toBeNull();
      expect(errors, where).toEqual([]);
    }
  });
});
