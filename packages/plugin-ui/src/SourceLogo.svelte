<script lang="ts">
  import antigravityLogo from "./assets/vendors/antigravity.png";
  import claudeLogo from "./assets/vendors/claude.png";
  import openaiBlackLogo from "./assets/vendors/openai-black.svg";
  import openaiWhiteLogo from "./assets/vendors/openai-white.svg";

  let { vendor }: { vendor: string } = $props();

  const badges: Record<string, { text: string; color: string }> = {
    "gemini-app": { text: "GA", color: "#4285f4" },
    "google-ai-ultra": { text: "GU", color: "#7c3aed" },
    pi: { text: "Pi", color: "#f97316" },
    opencode: { text: "OC", color: "#14b8a6" },
    gemini: { text: "Ge", color: "#3b82f6" },
    copilot: { text: "Co", color: "#6366f1" },
    cursor: { text: "Cu", color: "#8b5cf6" },
    kimi: { text: "Ki", color: "#ec4899" },
    deepseek: { text: "DS", color: "#8951db" },
    glm: { text: "GL", color: "#06b6d4" },
    cline: { text: "Cl", color: "#84cc16" },
    roo: { text: "Ro", color: "#eab308" },
    goose: { text: "Go", color: "#f43f5e" },
    kiro: { text: "Kr", color: "#a855f7" },
    amp: { text: "Am", color: "#ef4444" },
    droid: { text: "Dr", color: "#10b981" },
    qwen: { text: "Qw", color: "#6d28d9" },
    windsurf: { text: "WS", color: "#0284c7" },
  };
  const badge = $derived(badges[vendor] ?? null);
</script>

<span
  class="vendor-logo"
  class:claude={vendor === "claude"}
  class:antigravity={vendor === "antigravity"}
  class:badge={badge !== null}
  class:unknown={!["claude", "codex", "gpt", "antigravity"].includes(vendor) && badge === null}
  style={badge ? `--badge-color:${badge.color}` : undefined}
  aria-hidden="true"
>
  {#if vendor === "claude"}
    <img src={claudeLogo} alt="" />
  {:else if vendor === "codex" || vendor === "gpt"}
    <picture><source media="(prefers-color-scheme: dark)" srcset={openaiWhiteLogo} /><img src={openaiBlackLogo} alt="" /></picture>
  {:else if vendor === "antigravity"}
    <img src={antigravityLogo} alt="" />
  {:else if badge}
    <span class="monogram">{badge.text}</span>
  {/if}
</span>

<style>
  .vendor-logo { display: inline-grid; place-items: center; width: 21px; height: 21px; border-radius: 5px; background: var(--dash-tint); flex: none; }
  .vendor-logo.claude { background: color-mix(in srgb, var(--dash-claude) 12%, transparent); }
  .vendor-logo.antigravity { background: color-mix(in srgb, #0ea5e9 12%, transparent); }
  .vendor-logo.badge { background: color-mix(in srgb, var(--badge-color) 14%, transparent); color: var(--badge-color); }
  .vendor-logo.unknown { background: transparent; }
  .monogram { font-size: 10px; font-weight: 700; letter-spacing: -0.02em; line-height: 1; }
  picture { display: grid; place-items: center; }
  img { display: block; width: 17px; height: 17px; object-fit: contain; }
</style>
