export const statuses = [
  { id: "backlog", name: "Backlog" },
  { id: "progress", name: "In progress" },
  { id: "review", name: "Review" },
  { id: "done", name: "Done" },
];

export const priorities = ["low", "medium", "high"];

const owners = ["Amara", "Ben", "Chloe", "Diego", "Emi"];

const actions = [
  { verb: "Design", tag: "design", summary: "Agree the layout and the main states." },
  { verb: "Build", tag: "engineering", summary: "Ship a working version behind a flag." },
  { verb: "Test", tag: "quality", summary: "Cover the main paths and known edge cases." },
  { verb: "Document", tag: "writing", summary: "Explain how it works and when to use it." },
];

const features = [
  "search page",
  "billing export",
  "welcome email",
  "team settings",
  "audit log",
  "mobile menu",
  "image uploads",
  "weekly report",
  "sign-in form",
  "keyboard shortcuts",
  "notification centre",
  "calendar view",
];

// One card for each action on each feature, spread evenly across the statuses.
export const cards = features.flatMap((feature, f) =>
  actions.map(({ verb, tag, summary }, a) => ({
    id: `TASK-${f * actions.length + a + 1}`,
    title: `${verb} the ${feature}`,
    summary,
    tag,
    owner: owners[(f + a) % owners.length],
    priority: priorities[(f + a) % priorities.length],
    status: statuses[(f + a) % statuses.length].id,
  })),
);
