# Services

A service is a set of containers that work together, such as an app and its database. The fleet says which services each machine runs, apply makes it true, and scan reports any difference. Part of [MOTHERSHIP](../MOTHERSHIP.md). Where images and their versions come from: [PROBE](PROBE.md).

## Requirements

1. The fleet records exactly what runs, so a rebuild brings back the same containers.
2. A container that breaks out gets no more than the files of the account running the services, never root.
3. A service listens only on the ports the fleet declares, each on the network the fleet names, such as a VPN interface alone. On a port under 1024, a user without sudo can't take its place while it's stopped.
4. A service calls another service only when the fleet allows it.
5. A container reaches programs on its own machine and on other machines, such as a proxy forwarding to a backend elsewhere.
6. Each service keeps its data in one place, outside Docker, so backups, scan and install find it.
7. Outside the fleet, a secret is readable only by root and the `services` account: never by another account, and never in a log mothership writes.
8. A failed update puts the service back as it ran before, data included.

## A service in the fleet

A service is a folder, `types/<type>/services/<name>/`, with a `service.toml` that pins each container's image and declares its ports, callers and health check; a `compose.yaml` without images or ports; config files and templates; encrypted `secrets/`; and a `Dockerfile` when the image is a recipe.

Apply accepts only the `compose.yaml` keys it knows. It refuses anything that reaches outside the service: `include`, `extends`, `label_file`, an `env_file` or secret outside its folder, network modes, external networks, another container's namespaces or volumes, Docker volumes, bind mounts outside the service's folder and `/srv/<name>/`, `privileged`, added capabilities, and any `security_opt` but `no-new-privileges`. Devices stay allowed, since rootless Docker only passes those the `services` account can open.

## Who runs them

One account, `services`, runs every service of a machine with its own rootless Docker. It can't log in, so a container that breaks out lands there, not in root. A breakout through a Docker bug reaches every service of that machine, but never another machine.

## Ports and links

Each port faces `public` (every address), `local` (the machine itself) or an interface such as `vpn0`. A port and protocol is declared once per machine. The system lets the services' Docker open only declared ports, including those under 1024. A service facing an interface without an address waits, shows under "Needs attention", and starts with what apply recorded once the address comes, without another apply.

`callers = ["gateway/caddy"]` lets that container reach this one as `<container>.<service>`, on a network holding only those two. The link works both ways, and every other container stays off it. Containers also reach the machine's addresses and other machines.

## Secrets

`mothership secret <service>... <name>` adds an encrypted secret ([SECRETS](SECRETS.md)). A container reads it through a template's `{{ secret "name" }}`, as `/run/secrets/<name>`, or as `SECRET_<NAME>`, which `docker inspect` shows, so a file is better.

## Data

Each service keeps its data in `/srv/<name>/`. Data already there, such as data moved from another machine, becomes the `services` account's, without following links. A folder that a container running as another user mounts becomes that user's, by the ids the image names. Each service declares a dump and a restore command, so backups get a consistent copy while it runs and install restores it before the first start.

## Apply and scan

Apply stops and removes a dropped service but keeps `/srv/<name>/`, removes the `services` account with the last service, and leaves alone a service file edited on the machine. After it starts, updates or removes a service, apply deletes the images no container uses, such as those an update or a rollback left behind. Scan reports unknown containers, edited files, images off their pin, link networks no link declares and `/srv` folders no service owns. Apply exits with an error while a service has a problem.

## Updates and rollbacks

An update stops the old version, snapshots the data (or the parts `snapshot` names), starts the new version and watches it: a crash or restart fails it, and it succeeds once every health check passes. A health check comes from the image or from `service.toml`, which mothership runs from the machine inside the container's network. When anything fails, or apply is interrupted, the machine puts back the old versions, files and snapshot, and doesn't try the failed versions again while the fleet still asks for them. The rollback shows under "Needs attention".

Apply writes each service's outcome to the journal under the topic `services/<name>` ([PROBE](PROBE.md)), with a title that doesn't repeat the name, such as "Updated 1.0.0 → 1.0.1" or "Update failed and rolled back: …": a rollback, refused update or unhealthy start is a warning, and a start, update, wait or removal is info.
