# Camora control API

All endpoints are under `/api/v1`. When a token is configured, send `Authorization: Bearer TOKEN`. JSON mutations require `Content-Type: application/json`. Successful writes return HTTP 204.

| Method and path | Function |
| --- | --- |
| GET /health | Readiness and server identity |
| GET /status | Resource counts, media worker states, and service health |
| GET /config | Current sources, outputs, routes and cameras |
| PUT /config | Validate and replace the full configuration |
| POST /changes | Apply one validated configuration mutation |
| GET /capabilities | Platform, FFmpeg and virtual camera support |
| GET /devices | Local capture devices |
| GET /logs | Recent daemon and worker events |
| GET /agents | Capture agents seen in the last 25 seconds |
| POST /agents/{id}/heartbeat | Report an agent state of `starting`, `running`, or `error` |
| GET /sources/{id}/snapshot | Capture one JPEG frame |
| POST /shutdown | Stop the daemon and its workers |

Example change:

```json
{
  "action": "put_source",
  "id": "bench-camera",
  "source": { "kind": "test", "input": null }
}
```

Use `put_source`, `put_output`, `put_route`, or `put_camera` with an ID and the corresponding object to create or update a resource. Send `Camora-Create-Only: true` with a put action to create a resource and receive HTTP 409 if the ID already exists. Use the matching `remove_*` action with an ID to remove it. `set_route_enabled` and `set_camera_enabled` take an ID and an `enabled` boolean. `switch_camera` takes a camera ID and a configured source ID.

Set an output’s optional `playback_url` to record a separate viewer endpoint for a network output. This value is used by the dashboard and leaves the publish destination in effect. Local `http://` `hls` outputs (on `127.0.0.1`, `localhost`, `::1`, `0.0.0.0`, or `::`) are served directly by Camora's built-in HTTP listener while the route is enabled; remote `http://` or `https://` `hls` outputs push playlists and segments with HTTP `PUT`.

File sources loop by default. Set `source.play_once` to `true` for a file source to stop at the end. The worker reports `completed` after successful playback.

A validation error returns HTTP 400 and an `error` message. Active routes must have distinct destinations. Remove dependent routes and cameras before removing their sources, and remove dependent routes before deleting outputs. Failed changes leave the saved configuration intact.
