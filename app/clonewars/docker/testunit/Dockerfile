# Castle's test unit, as a container: ClamAV with its signatures, innoextract and
# castle-scan. testunit.ps1 builds it and starts one container per check:
#
#   no network, a read-only system, no capabilities, an unprivileged account,
#   the sample mounted read-only, and the container removed when the check ends.
#
# The signatures are fetched here, while the image is built, because a unit has no
# network when it runs. `testunit.ps1 -Update` builds this layer again (SIGNATURES
# changes, so Docker does not reuse the old one).

FROM debian:trixie-slim

# One list of programs for both engines: the VM installs the same file's names.
COPY castle-packages /tmp/castle-packages
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates $(grep -v '^#' /tmp/castle-packages) \
    && rm -rf /var/lib/apt/lists/* /tmp/castle-packages

ARG SIGNATURES=first-build
RUN echo "signatures fetched: $SIGNATURES" \
    && (freshclam --stdout || (sleep 20 && freshclam --stdout)) \
    && ls /var/lib/clamav/main.c?d /var/lib/clamav/daily.c?d >/dev/null \
    && chmod -R a+rX /var/lib/clamav

COPY castle-scan /usr/local/bin/castle-scan
RUN chmod 755 /usr/local/bin/castle-scan \
    && mkdir -p /work /sample \
    && chmod 1777 /work

USER 65534:65534
WORKDIR /work
ENTRYPOINT ["castle-scan"]
