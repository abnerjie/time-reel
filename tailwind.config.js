/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        ink: {
          DEFAULT: "#0b0e14",
          navy: "#101828",
          elevated: "#1a2233",
        },
        moon: {
          DEFAULT: "#f5f1e8",
          muted: "#8a8f98",
        },
        gold: {
          DEFAULT: "#d4af7a",
          dim: "#9c7f56",
        },
      },
      transitionTimingFunction: {
        cinema: "cubic-bezier(0.22, 1, 0.36, 1)",
      },
      fontFamily: {
        serif: [
          '"Noto Serif SC"',
          '"Source Han Serif SC"',
          '"Songti SC"',
          "Georgia",
          "serif",
        ],
        mono: [
          '"JetBrains Mono"',
          '"Cascadia Mono"',
          "ui-monospace",
          "SFMono-Regular",
          "monospace",
        ],
      },
    },
  },
  plugins: [],
};
