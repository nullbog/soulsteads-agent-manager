"use strict";

// Optional synthetic TLS ingress for the installed private Messaging fixture.
// The browser trusts this fixture certificate only within its test context.
const { execFileSync, spawn } = require("node:child_process");
const { readFileSync, writeFileSync } = require("node:fs");
const { get } = require("node:https");
const path = require("node:path");

function messagingIngress(root, workspace, port, nginx, env) {
  const cert = path.join(root, "tls-cert");
  const key = path.join(root, "tls-key");
  const config = path.join(root, "nginx.conf");
  const quote = (value) => JSON.stringify(value);
  execFileSync("/usr/bin/openssl", [
    "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
    "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
    "-keyout", key, "-out", cert,
  ], { stdio: "ignore" });
  writeFileSync(config, `daemon off;
worker_processes 1;
error_log stderr;
pid ${quote(path.join(root, "nginx.pid"))};
events { worker_connections 48; }
http {
  access_log off;
  client_body_temp_path ${quote(path.join(root, "nginx-client"))};
  proxy_temp_path ${quote(path.join(root, "nginx-proxy"))};
  fastcgi_temp_path ${quote(path.join(root, "nginx-fastcgi"))};
  uwsgi_temp_path ${quote(path.join(root, "nginx-uwsgi"))};
  scgi_temp_path ${quote(path.join(root, "nginx-scgi"))};
  upstream workspace_backend { server ${quote("unix:" + path.join(workspace, "workspace.sock"))}; }
  server {
    listen 127.0.0.1:${port} ssl;
    ssl_certificate ${quote(cert)};
    ssl_certificate_key ${quote(key)};
    location / {
      proxy_http_version 1.1;
      proxy_set_header Host $host;
      proxy_set_header Authorization "";
      proxy_set_header X-Workspace-User "";
      proxy_pass http://workspace_backend;
    }
  }
}`, { mode: 0o600 });
  execFileSync(nginx, ["-p", root, "-c", config, "-t"], { cwd: root, env, stdio: "pipe" });
  const child = spawn(nginx, ["-p", root, "-c", config], { cwd: root, env, stdio: "ignore" });
  const ca = readFileSync(cert);
  const ready = () => new Promise((resolve) => {
    const request = get(`https://127.0.0.1:${port}/login`, { ca }, (response) => {
      response.resume();
      resolve(response.statusCode === 200);
    });
    request.on("error", () => resolve(false));
    request.setTimeout(500, () => request.destroy());
  });
  return { child, ready };
}

module.exports = { messagingIngress };
