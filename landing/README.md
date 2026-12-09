# daX Landing

Static Astro landing page for [daX](https://github.com/OscarGE11/dax), deployed on Cloudflare Workers Static Assets.

```bash
npm install
npm run dev      # http://localhost:4321
npm run build    # static output in dist/
npx wrangler deploy
```

- Copy and release version live in `src/data/dax.ts`.
- Theme tokens live in `src/styles/nebula-themes.css` (default: `graphite-coral`).
