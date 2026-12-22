.PHONY: web \
	server-debug \
	server-release \
	linux-debug \
	linux-release

web:
	npm run build

server-debug:
	cargo build --locked --workspace

server-release:
	cargo build --locked --release --workspace

linux-debug: web server-debug
	scripts/deb-package.sh debug && scripts/tar-package.sh debug

linux-release: web server-release
	scripts/deb-package.sh release && scripts/tar-package.sh release
