/** @type {import('tailwindcss').Config} */
//
// Theme values are defined in style/common.css for both color schemes.
module.exports = {
  content: ["./src/**/*.rs"],
  theme: {
    extend: {
      colors: {
        gray: { 300: "#d4d4d4", 800: "#262626", 900: "#171717" },
        brand: {
          50: "var(--tint)", 100: "var(--tint)", 500: "var(--accent)",
          600: "var(--primary)", 700: "var(--primary-hover)", 800: "var(--accent)",
        },
        surface: {
          base: "var(--panel)", subtle: "var(--canvas)", muted: "var(--soft)",
          border: "var(--line)", strong: "var(--strong)",
        },
        ink: {
          disabled: "var(--muted)", muted: "var(--muted)", subdued: "var(--body)",
          body: "var(--body)", heading: "var(--ink)", inverse: "var(--on-primary)",
        },
        feedback: {
          danger: "var(--danger)",
          "danger-ink": "var(--primary-hover)",
        },
      },
      borderRadius: {
        // Map to existing usage: `rounded` (small controls), `rounded-lg`
        // (cards, modals).
        control: "0.55rem",
        card: "0.875rem",
      },
      boxShadow: {
        // Named shadows — the only two depths the dashboard actually
        // uses. Fewer shadow options = more consistent visual weight.
        raised:  "0 1px 2px 0 rgb(0 0 0 / 0.05)",          // shadow-sm
        overlay: "0 20px 25px -5px rgb(0 0 0 / 0.1), 0 8px 10px -6px rgb(0 0 0 / 0.1)", // shadow-xl — modals
      },
      transitionDuration: {
        quick:   "150ms", // hover / focus feedback
        settled: "300ms", // slide-in, fade-in, modal enter
      },
      keyframes: {
        // Toast component references `animate-slide-in` but the CSS
        // was never defined (F3). Declare it here so the utility
        // resolves and the toast animation actually plays. The
        // component-level fix lands in 6.3 — this keeps the keyframe
        // living with the rest of the design tokens.
        "slide-in": {
          "0%":   { transform: "translateX(100%)", opacity: "0" },
          "100%": { transform: "translateX(0)",    opacity: "1" },
        },
        "fade-in": {
          from: { opacity: "0" },
          to:   { opacity: "1" },
        },
        "pop-in": {
          from: { opacity: "0", transform: "scale(0.96)" },
          to:   { opacity: "1", transform: "scale(1)" },
        },
        "slide-out": {
          to: { transform: "translateX(100%)", opacity: "0" },
        },
        "rise-in": {
          from: { opacity: "0", transform: "translateY(12px)" },
        },
      },
      animation: {
        "slide-in":  "slide-in 300ms cubic-bezier(0.16, 1, 0.3, 1)",
        "fade-in":   "fade-in 200ms cubic-bezier(0.16, 1, 0.3, 1)",
        "pop-in":    "pop-in 200ms cubic-bezier(0.16, 1, 0.3, 1)",
        "slide-out": "slide-out 300ms cubic-bezier(0.4, 0, 1, 1) forwards",
        "rise-in":   "rise-in 500ms cubic-bezier(0.16, 1, 0.3, 1) backwards",
      },
    },
  },
  plugins: [],
}
