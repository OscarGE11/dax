# daX Landing

Static Astro landing page for [daX](https://github.com/OscarGE11/dax), published at [dax-terminal.pages.dev](https://dax-terminal.pages.dev/) on Cloudflare Pages.

```bash
npm install
npm run dev      # http://localhost:4321
npm run build    # static output in dist/
npx wrangler pages deploy dist --project-name dax-terminal --branch main
```

- The original Worker remains available for older links. Pages uses direct uploads, so deploy after rebuilding.
- Copy and release version live in `src/data/dax.ts`.
- Theme tokens live in `src/styles/nebula-themes.css` (default: `graphite-coral`).
