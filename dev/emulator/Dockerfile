# The AWS Emulator, installed from a version-pinned package whose signature is
# checked. Guide: https://docs.aws.amazon.com/emulator/latest/userguide/

FROM public.ecr.aws/amazonlinux/amazonlinux:2023 AS fetch
ARG EMULATOR_VERSION=1.0.1354
ARG TARGETARCH
# The base image has no gpg-agent; checking a signature does not need one.
# `fpr` is the fingerprint of the AWS publishing key as printed in the guide,
# 98BC F336 A3BE 53B7 34E9 67C5 2E5B F49B D940 F624. It is deliberately not a
# build argument, so a build cannot replace it.
WORKDIR /pkg
RUN set -eu; \
    fpr=98BCF336A3BE53B734E967C52E5BF49BD940F624; \
    case "${TARGETARCH}" in \
      amd64) arch=x86_64 ;; \
      arm64) arch=aarch64 ;; \
      *) echo "unsupported architecture: '${TARGETARCH}'" >&2; exit 1 ;; \
    esac; \
    url="https://downloads.aws.com/aws-emulator/packages/aws-emulator/LTS/aws-emulator-${EMULATOR_VERSION}-1-${arch}.rpm"; \
    curl -fsSL "${url}" -o aws-emulator.rpm; \
    curl -fsSL "${url}.sig" -o aws-emulator.rpm.sig; \
    curl -fsSL https://downloads.aws.com/keys/gpg/current.asc -o publishing.asc; \
    export GNUPGHOME="$(mktemp -d)"; \
    gpg --batch --no-autostart --import publishing.asc; \
    gpg --batch --no-autostart --with-colons --fingerprint | grep -qx "fpr:::::::::${fpr}:" \
      || { echo "the publishing key does not have the expected fingerprint" >&2; exit 1; }; \
    # VALIDSIG starts with the fingerprint of the key that made the signature and
    # ends with that of its primary key, so a second key slipped into the
    # downloaded key file cannot vouch for a package.
    gpg --batch --no-autostart --status-fd 1 --verify aws-emulator.rpm.sig aws-emulator.rpm > status; \
    grep -q "^\[GNUPG:\] VALIDSIG .* ${fpr}\$" status \
      || { echo "the package is not signed by the expected key" >&2; exit 1; }; \
    # Each signature gets exactly one of these codes, and VALIDSIG accompanies
    # them all. Only GOODSIG means that neither signature nor key is expired or
    # revoked.
    if ! grep -q "^\[GNUPG:\] GOODSIG " status \
      || grep -Eq "^\[GNUPG:\] (EXPSIG|EXPKEYSIG|REVKEYSIG) " status; then \
      echo "the package's signature or its key is expired or revoked" >&2; exit 1; \
    fi

FROM public.ecr.aws/amazonlinux/amazonlinux:2023
# A bind mount keeps the package file itself out of the image layers.
RUN --mount=type=bind,from=fetch,source=/pkg/aws-emulator.rpm,target=/tmp/aws-emulator.rpm \
    rpm -i /tmp/aws-emulator.rpm
# 0.0.0.0 is inside the container only: Compose publishes the port on 127.0.0.1.
ENV EMULATOR_BIND_ADDRESS=0.0.0.0 EMULATOR_TELEMETRY=off
ENTRYPOINT ["aws-emulator"]
