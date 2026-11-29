# Camora security

The default listener is loopback. Configure a randomly generated API token and HTTPS before granting remote access. Keep the HTTP listener private. If a reverse proxy serves the Web GUI, preserve the original Host header.

API clients with access can configure camera and screen capture, host file access, and network media connections as the daemon account. Use a dedicated unprivileged service account and grant it only the media paths and devices you intend to share. Use trusted media sources and a maintained FFmpeg release.

Media URLs can contain credentials. Treat `camora.toml`, exported backups, and the API token as secrets. Pass the token in `CAMORA_API_TOKEN` or the Web GUI's token dialog. The daemon does not include FFmpeg diagnostic output in routine logs because those diagnostics can expose source credentials.

Report security issues privately to the project maintainer and include the affected version and reproduction details. Remove private media URLs and API credentials from your report.
