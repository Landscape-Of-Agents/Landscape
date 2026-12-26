/** Shared black and grey palette and typography. */
/** @type {import('tailwindcss').Config} */
module.exports = {
  content: ["./public/**/*.{html,js}"],
  theme: {
    extend: {
      fontFamily: {
        sans: ['"Geist"', "Arial", "ui-sans-serif", "system-ui", "sans-serif"],
        mono: ['"Geist Mono"', "ui-monospace", "SFMono-Regular", "Consolas", "monospace"],
      },
      colors: {
        ink: { DEFAULT: "#ededef", 2: "#a1a1a6", 3: "#6b6b70" },
        night: { DEFAULT: "#050506", 2: "#0b0b0d", 3: "#131316" },
      },
    },
  },
  plugins: [],
};
