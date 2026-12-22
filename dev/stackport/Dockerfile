# StackPort's image: Python and the pinned StackPort, a web console for the local
# emulator. Build context: this directory.

FROM python:3.12-slim-bookworm
# Without it, output can sit in a buffer while `just ui` follows the log.
ENV PYTHONUNBUFFERED=1
WORKDIR /opt/stackport
COPY requirements.txt ./
RUN pip install --no-cache-dir -r requirements.txt
# Compose runs StackPort as the host user; this is for any other run.
RUN useradd --system --no-create-home stackport
USER stackport
