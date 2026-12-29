c:
	cargo check --workspace
	cargo clippy --workspace

t:
	cargo test --workspace -- --nocapture

f:
	cargo fmt

run:
	clear
	cargo run --bin hydroxide

hydroxide:
	cargo run --bin hydroxide

rc:
	cargo run --bin hydroxy_rc

dev-hydroxide:
	cd hydroxy_clients/hydroxide && rune dev

dev-rc:
	cd hydroxy_controllers/hydroxy_rc && rune dev

test-ui:
	cargo test -p hydroxy_ui_core -p hydroxy_ui

web:
	bash hydroxy_controllers/hydroxy_rc/web/build-web.sh

android-hydroxide abi="arm64-v8a":
	bash hydroxy_clients/hydroxide/android/build-apk.sh --abi {{abi}}

android-rc abi="arm64-v8a":
	bash hydroxy_controllers/hydroxy_rc/android/build-apk.sh --abi {{abi}}

flatpak-hydroxide:
	bash hydroxy_clients/hydroxide/flatpak/build-flatpak.sh --user

flatpak-rc:
	bash hydroxy_controllers/hydroxy_rc/flatpak/build-flatpak.sh --user

clean:
	cargo clean

install:
	cd hydroxy_clients/hydroxy_daemon && just install
	cd hydroxy_controllers/hydroxy_rc_tui && just install
	bash hydroxy_controllers/hydroxy_rc/web/build-web.sh
