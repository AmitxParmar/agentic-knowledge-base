# syntax=docker/dockerfile:1
# DeviceHub web — Next.js standalone image for the local stack.
#
# The build context is the repo root because pnpm resolves the workspace from
# there. Runtime env (HUB_API_URL / HUB_API_TOKEN / HUB_OPERATOR_TOKEN) stays
# server-only; NEXT_PUBLIC_API_BASE_URL is baked in at build time.

FROM node:22-alpine AS build
RUN corepack enable
WORKDIR /repo

COPY package.json pnpm-lock.yaml pnpm-workspace.yaml turbo.json ./
COPY apps/web/package.json apps/web/
COPY packages ./packages
RUN pnpm install --frozen-lockfile --filter web...

COPY apps/web ./apps/web
ARG NEXT_PUBLIC_API_BASE_URL=http://localhost:8000
ENV NEXT_PUBLIC_API_BASE_URL=$NEXT_PUBLIC_API_BASE_URL
RUN pnpm --filter web build

FROM node:22-alpine AS runtime
RUN addgroup -S web && adduser -S web -G web
WORKDIR /app
ENV NODE_ENV=production \
    PORT=3000 \
    HOSTNAME=0.0.0.0
COPY --from=build --chown=web:web /repo/apps/web/.next/standalone ./
COPY --from=build --chown=web:web /repo/apps/web/.next/static ./apps/web/.next/static
USER web
EXPOSE 3000
CMD ["node", "apps/web/server.js"]
