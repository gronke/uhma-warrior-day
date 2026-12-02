# The runtime image: the static uhma binary on distroless, which carries CA certificates, tzdata
# and a nonroot user, but no shell or package manager. The image workflow compiles the binary and
# passes a build context that holds only it.
FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
COPY --chmod=0755 uhma /usr/local/bin/uhma
LABEL org.opencontainers.image.source="https://github.com/gronke/uhma-warrior-day"
ENV UHMA_LISTEN=0.0.0.0:8080
# The image has no writable /data; compose.yaml mounts the host's data directory there.
ENV UHMA_DATABASE=/data/uhma.db
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/uhma"]
