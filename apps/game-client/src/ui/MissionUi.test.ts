import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { HudStore } from "./hudStore";
import { clock, Dialogue, JobPanel, taka, Toast } from "./MissionUi";

describe("mission UI", () => {
  it("formats money and time", () => {
    expect(taka(1250)).toBe("৳1,250");
    expect(clock(65.2)).toBe("1:06");
    expect(clock(-3)).toBe("0:00");
  });

  it("renders the giver dialogue, the job panel and a toast", () => {
    const store = new HudStore();
    const accepted: number[] = [];
    store.setActions({ accept: (id) => accepted.push(id) });
    store.set({
      dialogue: {
        giver: 1,
        name: "Karim (shopkeeper)",
        greeting: "Parcels to deliver",
        offers: [
          { id: 7, kind: "delivery", title: "Parcel for Pallabi", summary: "Carry it", reward: 85, distanceM: 210, timeLimitS: 170 },
        ],
      },
      job: {
        kind: "passenger",
        title: "Passenger to Kafrul",
        stages: [
          { text: "Stop next to the passenger", done: true, current: false },
          { text: "Drop the passenger off", done: false, current: true },
        ],
        distanceM: 1530,
        secondsLeft: 12.4,
        reward: 140,
        bonus: 35,
        cargo: "Passenger",
      },
      notice: { outcome: "completed", title: "Parcel", text: "Delivered", paid: 100, at: performance.now() },
    });
    const s = store.get();
    const dialogue = renderToStaticMarkup(createElement(Dialogue, { s, store }));
    expect(dialogue).toContain("Karim (shopkeeper)");
    expect(dialogue).toContain("Parcel for Pallabi");
    expect(dialogue).toContain("৳85");
    expect(dialogue).toContain("2:50 limit");
    const job = renderToStaticMarkup(createElement(JobPanel, { s, store }));
    expect(job).toContain('class="current"');
    expect(job).toContain("1.5 km");
    expect(job).toContain('class="urgent"');
    expect(job).toContain("+৳35 if quick");
    expect(job).toContain("Carrying: Passenger");
    expect(renderToStaticMarkup(createElement(Toast, { s }))).toContain("+৳100");
    store.accept(7);
    expect(accepted).toEqual([7]);
    // Nothing to show: nothing rendered.
    store.set({ dialogue: null, job: null, notice: null });
    const empty = store.get();
    expect(renderToStaticMarkup(createElement(Dialogue, { s: empty, store }))).toBe("");
    expect(renderToStaticMarkup(createElement(JobPanel, { s: empty, store }))).toBe("");
  });
});
