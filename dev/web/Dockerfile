# The web dev server's image: Node, and the dependencies from
# web/package-lock.json. The sources are not copied in: Compose mounts web/ at
# /src/web, and Node finds the dependencies in the directory above it. Build
# context: the repository root. The major version is the one in web/.nvmrc.

FROM node:26.15.1-bookworm-slim
WORKDIR /src
COPY web/package.json web/package-lock.json ./
RUN npm ci
# Compose runs the server as the host user; this is for any other run.
USER node
