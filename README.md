# PDU Exporter

The **PDU Exporter** is a lightweight custom Prometheus exporter designed to collect metrics from Power Distribution Unit (PDU) devices that expose raw status data via the `/status.cgi` endpoint over HTTP, transforming this data into Prometheus-compatible metrics.

## Features

* Supports basic authentication (optional)
* Exposes metrics such as current, voltage, power, energy, temperature, humidity, sensor existence, total_power, total_current
* JSON API for per-PDU data and names
* Optional SNMP v2c fallback when the PDU web page fails
* Dockerized for easy deployment

## Exported Metrics

Served by `/pdu` in Prometheus text format. Every metric has `# HELP` and `# TYPE` lines.

| Metric Name         | Type      | Description                              | Labels               |
| ------------------- | --------- | ---------------------------------------- | -------------------- |
| `current`           | gauge     | Current in Amperes                       | `address`            |
| `voltage`           | gauge     | Voltage in Volts                         | `address`            |
| `power`             | gauge     | Power in Watts                           | `address`            |
| `power_factor`      | gauge     | Power factor (0.0 to 1.0)                | `address`            |
| `energy_total`      | counter   | Energy in kilowatt-hours (kWh)           | `address`            |
| `temperature`       | gauge     | Temperature in Celsius                   | `address`, `channel` |
| `humidity`          | gauge     | Humidity in percent                      | `address`, `channel` |
| `sensor_exists`     | gauge     | Sensor existence (1 or 0)                | `type`               |
| `total_power`       | gauge     | Total load in Watts (W)                  |                      |
| `total_current`     | gauge     | Total load current in Amperes (A)        |                      |

`temperature` and `humidity` only have a sample for a channel that has a sensor. `sensor_exists` uses `type="temperature"` or `type="humidity"`.

## API Endpoints

Every endpoint below requires basic auth when `basic_auth_users` is set in the config. All paths can get a prefix from `base_path`.

### `/pdu`

**Method:** `GET`  
**Description:** Returns the metrics above as Prometheus text (`text/plain; version=0.0.4`).  
**Query Parameters:**  
* `target`: Address of the PDU, as `host` or `host:port` (e.g. `192.168.1.1`, `pdu1.local:8080`). No scheme, path, query or `user:password`.
* `auth` (optional): Name of the SNMP auth used by the [SNMP fallback](#snmp-fallback). Default: `public_v2`.

#### Example:

```
GET /pdu?target=192.168.1.1
```

### `/api/metrics`

**Method:** `GET`  
**Description:** Returns the data of each PDU as JSON (`name` is empty when served from SNMP), plus a summary over all PDUs. The `summary` averages cover all sensors of all PDUs and are `0` when there is no sensor.  
**Query Parameters:**  
* `target`, `auth`: Same as `/pdu`.

#### Example:

```
GET /api/metrics?target=192.168.1.1
```

#### Example Response (JSON):

```json
{
  "metrics": [
    {
      "address": "1",
      "name": "DC 01-01 A",
      "voltage": 220.1,
      "current": 1.5,
      "power": 330.0,
      "power_factor": 0.95,
      "energy_total": 12.25
    },
    ...
  ],
  "summary": {
    "total_current": 24.5,
    "total_power": 5280.0,
    "average_temperature": 24.5,
    "average_humidity": 60.0
  }
}
```

### `/api/names`

**Method:** `GET`  
**Description:** Returns the name of each PDU, in address order. An empty `name` means the slot has no name. Never uses SNMP, because the MIB has no names.  
**Query Parameters:**  
* `target`: Same as `/pdu`.

#### Example:
```
GET /api/names?target=192.168.1.1
```
#### Example Response (JSON):

```json
{
  "names": [
    { "address": "1", "name": "DC 01-01 A" },
    { "address": "2", "name": "DC 01-01 B" },
    { "address": "3", "name": "DC 02-02 A" },
    ...
    { "address": "32", "name": "DC 32-32 A" }
  ]
}
```

### `/-/reload`

**Method:** `POST`, `PUT`  
**Description:** Reloads the config file without restarting the process. Returns `204 No Content` on success and `500` if the new config cannot be loaded (the old config stays active). `base_path` is not reloaded.

#### Example:

```
POST /-/reload
PUT /-/reload
```
You can also reload configuration by sending the SIGHUP signal to the `pdu_exporter` process ID using the command below:
```bash
kill -s SIGHUP $(pidof pdu_exporter)
```

## Prometheus Integration

### Sample Scrape Config:

```yaml
scrape_configs:
  - job_name: 'pdu'
    metrics_path: /pdu
    static_configs:
      - targets:
        - 192.168.1.1
    relabel_configs:
      - source_labels: [__address__]
        target_label: __param_target
      - source_labels: [__param_target]
        target_label: instance
      - target_label: __address__
        replacement: 127.0.0.1:9117 # Address of the PDU Exporter container or host
    basic_auth: # Sets the `Authorization` header on every request
      username: user # Configured username
      password: pass # Configured password
```

## PDU Exporter Configuration

The config file path is read from the `CONFIG_FILE` environment variable, which is required. The server exits at startup if it is missing or the file cannot be opened. Every field is optional: an empty file works and uses the defaults below.

### Example `pdu_exporter.yaml`

```yaml
# Scrape configuration timeouts
scrape_configs:
  # Maximum duration (in seconds) allowed for a single scrape request. Default: 10.
  scrape_timeout_seconds: 10

  # Maximum time (in seconds) to wait when establishing a TCP connection to the PDU. Default: 2.
  connect_timeout_seconds: 2

# Usernames and hashed passwords that have full access to the web server via basic authentication.
# If empty, no basic authentication is required. Passwords are hashed with bcrypt (cost 12).
basic_auth_users:
  user: $2a$12$eId/v3HxJFjZWCkeTV/.VeUg5Qie66aPumgGlzELcy2ndCxpo5fV6
  rlggyp: $2a$12$fKG1d9B5d7JDa78s7XBHDu/YD.46VK.t3W8BnujOwErrNCvRB9vsS
# Optional URL prefix when served behind a reverse proxy that does not strip it.
# e.g. base_path: /pdu-exporter  ->  /pdu-exporter/pdu, /pdu-exporter/-/reload, ...
# Leave empty if the proxy strips the prefix. Read at startup only (not on reload).
base_path: ""
# Optional SNMP v2c fallback. Leave this section out to disable it.
snmp:
  # Maximum duration (in seconds) of the whole SNMP read. Default: 10.
  timeout_seconds: 10
  # Default: 161.
  port: 161
  # Named communities, chosen with the `auth` query parameter. `public_v2` is used when `auth` is missing.
  auths:
    public_v2:
      community: public
    site_a:
      community: change-me
```

### SNMP Fallback

`/pdu` and `/api/metrics` always try HTTP first. If the PDU is unreachable, times out, answers with a non-200 status, or sends an incomplete or oversized body, the same data is read over SNMP v2c. Metric names, labels and units stay the same, and a warning is logged.

* PDU versions 1.2.0 and 1.2.1 use different OIDs. The right one is detected automatically.
* If SNMP fails too, or any unit is missing, the original HTTP error is returned. Partial data is never served.
* Without `public_v2` in the config, requests without `auth` have no fallback.
* SNMP has 7 sensor channels (HTTP has 16). A channel reading 0 for both temperature and humidity counts as having no sensor.
* Set the Prometheus `scrape_timeout` above `scrape_timeout_seconds` + `snmp.timeout_seconds`. For example, use `scrape_timeout_seconds: 2`, `timeout_seconds: 10` and a Prometheus `scrape_timeout` of `13s`.
* SNMP v2c sends the community in plain text. Use a read-only community.

To choose an auth per job, add it to the Prometheus scrape config:

```yaml
    params:
      auth: [site_a]
```

## Docker Usage

### Docker Compose Example

Below is a sample `docker-compose.yaml`:

```yaml
services:
  pdu_exporter:
    image: rlggyp/pdu_exporter:latest
    container_name: pdu_exporter
    user: 1000:1000
    pull_policy: always
    environment:
      - CONFIG_FILE=/etc/pdu_exporter/configs/pdu_exporter.yaml
    ports:
      - 9117:9117
    volumes:
      - ./configs:/etc/pdu_exporter/configs
    restart: unless-stopped
```

**Directory structure example:**
```
.
├── configs
│   └── pdu_exporter.yaml
└── docker-compose.yaml
```

- Place your `pdu_exporter.yaml` in the `configs` directory.
- Logs go to stdout; view them with `docker logs pdu_exporter`. Set `RUST_LOG` (e.g. `debug`) to change the level; default is `info`.

---

### Running with Docker Compose

You have two options to run the PDU Exporter:

#### Option 1: Build the Docker Image Locally

1. Build the image:

    ```bash
    docker build -t pdu_exporter:latest .
    ```

2. Edit your `docker-compose.yaml` and change the `image` line to use your local image:

    ```yaml
    image: pdu_exporter:latest
    ```

3. Start the service:

    ```bash
    docker compose up -d
    ```

#### Option 2: Use the Prebuilt Image from Docker Hub

No need to build anything. Just use the provided `docker-compose.yaml` (with `image: rlggyp/pdu_exporter:latest`) and run:

```bash
docker compose up -d
```

## Error Handling

* **400 Bad Request**: `target` is missing or is not a plain `host` or `host:port`, or `auth` is not in the config.
* **401 Unauthorized**: Basic auth is set and the `Authorization` header is missing or wrong.
* **502 Bad Gateway**: The PDU answered with a non-200 status (redirects are not followed), the response is larger than 256 KiB, or it has fewer than 2016 fields.
* **503 Service Unavailable**: The PDU is unreachable (connect error or timeout). Also returned when too many password checks run at the same time.
* **500 Internal Server Error**: Reading the PDU response body failed, or a config reload failed.

## Limitations

* Assumes the PDU `/status.cgi` response is split by `?` into at least 2016 fields.
* Metrics parsing is tightly coupled with this structure.
* Only supports plain HTTP (no TLS) and SNMP v2c to the PDU. The PDU connection uses HTTP/1.1 only.
* The exporter always listens on port `9117`.

## Design Notes

* **Basic auth timing:** Unknown usernames are checked against a dummy bcrypt hash (cost 12), so they take as long as known users. Keep that cost equal to the hashes in `basic_auth_users`. An invalid hash would return instantly and reopen the timing leak.
* **Bcrypt concurrency:** Each bcrypt check holds a permit until it finishes, even if the request was dropped. Too many checks at once return `503`.
* **Response size limit:** A real `status.cgi` body is a few KiB. Anything over 256 KiB is rejected as not a PDU.

## License

This project is licensed under the [MIT License](LICENSE). See the LICENSE file for details.
