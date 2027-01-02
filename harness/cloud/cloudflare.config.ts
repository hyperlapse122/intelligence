import { bindings, defineConfig, exports, triggers } from "cf/config";

// Removes abandoned runs. The index repair costs model calls, so it has its own schedule.
const schedules = new Set(["*/5 * * * *", process.env.INDEX_REPAIR_CRON].filter(cron => cron !== undefined && cron !== ""));
const stateId = process.env.INTELLIGENCE_D1_ID;

export default defineConfig({
  worker: {
    name: "intelligence-worker",
    triggers: [...schedules].map(schedule => triggers.scheduled({schedule})),
    compatibilityDate: "2026-12-17",
    entrypoint: "./entry.js",
    compatibilityFlags: ["nodejs_compat"],
    exports: { ConversationTimer: exports.durableObject({ storage: "sqlite" }), RunDriver: exports.durableObject({ storage: "sqlite" }) },
    env: {
      STATE: bindings.d1({ name: "intelligence-state", id: stateId }),
      ARTIFACTS: bindings.r2({ name: "intelligence-artifacts" }),
      SEARCH: bindings.vectorize({ name: "intelligence-search-openai-v1" }),
      BROWSER: bindings.browser(),
      INTELLIGENCE_ENVIRONMENT: bindings.text(process.env.INTELLIGENCE_ENVIRONMENT ?? ""),
      AI_GATEWAY_TOKEN: bindings.secret(),
      CLOUDFLARE_ACCOUNT_ID: bindings.text(process.env.CLOUDFLARE_ACCOUNT_ID ?? ""),
      AI_GATEWAY_ID: bindings.text(process.env.AI_GATEWAY_ID ?? "intelligence"),
      OPENAI_FALLBACK_MODEL: bindings.text(process.env.OPENAI_FALLBACK_MODEL ?? ""),
      MODEL_ROUTES: bindings.text(process.env.MODEL_ROUTES ?? ""),
      OPENAI_MODEL: bindings.text(process.env.OPENAI_MODEL ?? "gpt-4.1-mini"),
      INDEX_REPAIR_CRON: bindings.text(process.env.INDEX_REPAIR_CRON ?? ""),
      BROWSER_ORIGINS: bindings.text(process.env.BROWSER_ORIGINS ?? ""),
    },
  },
});
