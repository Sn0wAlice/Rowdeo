# There is no official image: this is the binary of their releases.
FROM alpine:3.22
ARG TARGETARCH VERSION=0.40.6
ADD --checksum=sha256:0e1f609158ed945f809f8a02ae012aa0427129c66ebb63c1aee76f2c0309373f https://github.com/pocketbase/pocketbase/releases/download/v${VERSION}/pocketbase_${VERSION}_linux_amd64.zip /amd64.zip
ADD --checksum=sha256:d22c66ceb67ca92b7d767f36d826e848a276bcfa3c197ead20bf87c42208984f https://github.com/pocketbase/pocketbase/releases/download/v${VERSION}/pocketbase_${VERSION}_linux_arm64.zip /arm64.zip
RUN unzip /$TARGETARCH.zip pocketbase -d /usr/local/bin
