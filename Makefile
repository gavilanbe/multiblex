.PHONY: build server play solo clean help

NAME   ?= $(USER)
ADDR   ?= 127.0.0.1:4321
SERVER := target/release/multiblex-server
CLIENT := target/release/multiblex

help:
	@echo "multiblex — targets:"
	@echo "  make build      release build of server + client"
	@echo "  make server     run the server      (ADDR=$(ADDR))"
	@echo "  make play       connect a client    (NAME=$(NAME), ADDR=$(ADDR))"
	@echo "  make solo       run server in bg + connect one client (bots fill the rest)"
	@echo "  make clean      cargo clean"
	@echo ""
	@echo "Override defaults: make solo NAME=Nahuel ADDR=127.0.0.1:9000"

build:
	cargo build --release

server: build
	$(SERVER) $(ADDR)

play: build
	$(CLIENT) --name $(NAME) --server $(ADDR)

solo: build
	@echo "▶ starting server on $(ADDR) (log: /tmp/multiblex-server.log)"
	@$(SERVER) $(ADDR) >/tmp/multiblex-server.log 2>&1 & \
	  SERVER_PID=$$!; \
	  trap 'echo; echo "▼ stopping server (pid '"$$SERVER_PID"')"; kill $$SERVER_PID 2>/dev/null; wait $$SERVER_PID 2>/dev/null' EXIT INT TERM; \
	  sleep 1; \
	  if ! kill -0 $$SERVER_PID 2>/dev/null; then \
	    echo "✗ server failed to start — see /tmp/multiblex-server.log"; exit 1; \
	  fi; \
	  echo "▶ connecting as $(NAME) — press SPACE to ready, bots fill the remaining slots"; \
	  $(CLIENT) --name $(NAME) --server $(ADDR)

clean:
	cargo clean
