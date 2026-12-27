#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
APP_PORT="${MYSERVER_APP_PORT:-8888}"
BACKEND_PORT=3000
BACKEND_PID=""
FRONTEND_PID=""

cd "$ROOT_DIR"

require_command() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "缺少命令：$1" >&2
    exit 1
  fi
}

port_in_use() {
  (exec 3<>"/dev/tcp/127.0.0.1/$1") >/dev/null 2>&1
}

cleanup() {
  local status=$?
  trap - EXIT INT TERM HUP
  if [[ -n "$FRONTEND_PID" ]]; then
    kill "$FRONTEND_PID" 2>/dev/null || true
  fi
  if [[ -n "$BACKEND_PID" ]]; then
    kill "$BACKEND_PID" 2>/dev/null || true
  fi
  wait 2>/dev/null || true
  exit "$status"
}

# macOS 自带的 Bash 3.2 不支持 `wait -n`；轮询后等待先退出的那个子进程，
# 由 EXIT trap 负责停止另一个进程。
wait_for_first_exit() {
  while kill -0 "$BACKEND_PID" 2>/dev/null && kill -0 "$FRONTEND_PID" 2>/dev/null; do
    sleep 0.1
  done
  if ! kill -0 "$BACKEND_PID" 2>/dev/null; then
    wait "$BACKEND_PID"
    return $?
  fi
  wait "$FRONTEND_PID"
  return $?
}

trap cleanup EXIT INT TERM HUP

require_command cargo
require_command node
require_command npm

if [[ ! -x frontend/node_modules/.bin/vite ]]; then
  echo "首次启动：安装前端依赖..."
  (cd frontend && npm install)
fi

if port_in_use "$APP_PORT"; then
  echo "前端端口 $APP_PORT 已被占用，请先关闭占用该端口的进程。" >&2
  exit 1
fi

if [[ -n "${MYSERVER_BACKEND_PORT:-}" ]]; then
  BACKEND_PORT="$MYSERVER_BACKEND_PORT"
  if port_in_use "$BACKEND_PORT"; then
    echo "后端端口 $BACKEND_PORT 已被占用。" >&2
    exit 1
  fi
else
  while port_in_use "$BACKEND_PORT"; do
    BACKEND_PORT=$((BACKEND_PORT + 1))
    if (( BACKEND_PORT > 3099 )); then
      echo "找不到可用的后端端口（3000-3099）。" >&2
      exit 1
    fi
  done
fi

export MYSERVER_BACKEND_PORT="$BACKEND_PORT"
export MYSERVER_APP_PORT="$APP_PORT"

echo "正在编译 Rust 服务..."
cargo build

./target/debug/myserver \
  --listen "127.0.0.1:${BACKEND_PORT}" \
  --web-root frontend/dist &
BACKEND_PID=$!

backend_ready=0
for ((i = 0; i < 100; i++)); do
  if ! kill -0 "$BACKEND_PID" 2>/dev/null; then
    echo "Rust 服务启动失败。" >&2
    exit 1
  fi
  if port_in_use "$BACKEND_PORT"; then
    backend_ready=1
    break
  fi
  sleep 0.1
done

if (( backend_ready == 0 )); then
  echo "等待 Rust 服务启动超时。" >&2
  exit 1
fi

(
  cd frontend
  exec ./node_modules/.bin/vite \
    --host 127.0.0.1 \
    --port "$APP_PORT" \
    --strictPort
) &
FRONTEND_PID=$!

echo
echo "一键启动完成：https://127.0.0.1:${APP_PORT}"
echo "内部后端：https://127.0.0.1:${BACKEND_PORT}"
echo "按 Ctrl+C 同时停止前后端。"
echo

set +e
wait_for_first_exit
status=$?
set -e
exit "$status"
