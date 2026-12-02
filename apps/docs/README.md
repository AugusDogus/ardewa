# Ardia Docs

The user documentation for Ardia, built with [Doccupine](https://doccupine.com). You write MDX in `docs/`, and Doccupine generates a Next.js site from it.

Only the sources are committed. The generated site (`nextjs-app/`) is rebuilt from them every time and is ignored by Git.

## What's in here

| Path              | What it is                                                        |
| ----------------- | ----------------------------------------------------------------- |
| `docs/`           | The pages, one `.mdx` file each. `docs/cli/` is the Command Line section. |
| `config.json`     | Site name, description, favicon, share image and public URL.      |
| `theme.json`      | Colors and logo, matched to ardia.dev.                            |
| `fonts.json`      | The Allo font, served from `public/fonts/`.                       |
| `links.json`      | Header links.                                                     |
| `doccupine.json`  | Doccupine settings: source folder, output folder, port, npm.      |
| `icon.png`        | The favicon (same as ardia.dev).                                  |
| `apple-icon.png`  | The icon iPhones show when the site is added to the home screen.  |
| `public/`         | Logos, font, fallback `favicon.ico` and share image, copied into the site. |

## Run it locally

You need Node.js 22.12 or newer.

```bash
cd apps/docs
npm install
npm run dev
```

Open http://localhost:3000. The site reloads when you save a page.

This folder has its own `package-lock.json` and isn't part of the pnpm workspace, so use npm here, not pnpm.

## Write a page

Add an `.mdx` file to `docs/` with frontmatter:

```yaml
---
title: "Page title"
description: "One line for search results and link previews."
date: "2026-12-01"
category: "Browsing"
categoryOrder: 1
categoryIcon: "panel-left"
order: 2
---
```

`category` and `categoryOrder` place the page in the sidebar, and `order` sorts it within its category. Icons are [Lucide](https://lucide.dev/icons) names. Built-in components such as `Callout`, `Steps`, `Tabs`, `Cards` and `Accordion` work without imports; see the [Doccupine docs](https://docs.doccupine.com) for each one.

## Deploy on Vercel

Create a Vercel project from this repository with these settings:

| Setting          | Value                                                              |
| ---------------- | ------------------------------------------------------------------ |
| Root Directory   | `apps/docs`                                                        |
| Framework Preset | Next.js                                                            |
| Install Command  | `npm install && npx doccupine build && cd nextjs-app && npm install` |
| Build Command    | `cd nextjs-app && npx next build`                                  |
| Output Directory | `nextjs-app/.next`                                                 |

Leave the Development Command as it is.

- The install step installs Doccupine, generates the Next.js app into `nextjs-app/`, then installs that app's dependencies. The build step builds it.
- `npx doccupine build` uses the version pinned in `package.json`, so a deploy builds the same site you see locally. To update Doccupine, change the version in `package.json`, run `npm install`, check the site locally, and commit both files.
- Set the production domain in Vercel and keep `url` in `config.json` the same. The sitemap, `robots.txt` and `llms.txt` use it.
- No environment variables are needed.
