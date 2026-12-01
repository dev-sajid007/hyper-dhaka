# syntax=docker/dockerfile:1
# Development image: runs the Vite dev server.
FROM node:24-bookworm-slim
RUN corepack enable
WORKDIR /app
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.base.json ./
COPY packages packages
COPY apps/game-client apps/game-client
RUN pnpm install --frozen-lockfile
ENV VITE_HOST=0.0.0.0
EXPOSE 5173
CMD ["pnpm", "--filter", "game-client", "dev"]
