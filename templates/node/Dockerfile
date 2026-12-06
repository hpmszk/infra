# syntax=docker/dockerfile:1
# Express / Fastify / Hono / NestJS etc. Uses whichever lockfile is present (npm, pnpm, yarn).
# Runs `build` if the script exists, then `npm start`. The app must listen on $PORT.
FROM node:24-slim AS base
ENV COREPACK_ENABLE_DOWNLOAD_PROMPT=0
RUN corepack enable
WORKDIR /app

FROM base AS deps
COPY package.json package-lock.jso[n] pnpm-lock.yam[l] yarn.loc[k] ./
RUN --mount=type=cache,target=/root/.npm \
    --mount=type=cache,target=/root/.local/share/pnpm/store \
    if [ -f pnpm-lock.yaml ]; then pnpm install --frozen-lockfile; \
    elif [ -f yarn.lock ]; then yarn install --frozen-lockfile; \
    elif [ -f package-lock.json ]; then npm ci; \
    else npm install; fi

FROM base AS build
COPY --from=deps /app/node_modules ./node_modules
COPY . .
RUN npm run build --if-present \
    && if [ -f pnpm-lock.yaml ]; then pnpm prune --prod; \
       elif [ ! -f yarn.lock ]; then npm prune --omit=dev; fi

FROM base
ENV NODE_ENV=production
COPY --from=build --chown=node:node /app ./
USER node
EXPOSE __PORT__
CMD ["npm", "start"]
