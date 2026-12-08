# Builds build/package (addons/... + VERSION): the csrs package the supervisor installs.
#   make            release build of csrs.so and the package
#   make cli        the csrs binary (plugin tools + the supervisor: csrs server ...)
#   make deploy     package -> the test server's supervisor (csrs server upgrade; the
#                   server restarts with it, WHEN=now|empty|free, default now)
#   make deploy-all also the csrs binary, and restart the supervisor (systemd)
#   make deploy-supervisor  only the csrs binary: `csrs server reload` (the game keeps running)
#   make release    build/release/csrs-<version>.tar.gz + latest.json (for [updates.csrs] channel;
#                   RELEASE_URL: where the tarball will be, default: next to latest.json)
#   make addon      compile the Panorama UI addon (addon/) into build/csrs_ui/csrs_ui.vpk
#                   (+ loose files in build/csrs_ui/game), no Workshop Tools needed

SDK    := third_party/s2sdk
MM     := third_party/metamod-source
CARGO  ?= $(HOME)/.cargo/bin/cargo
CXX    ?= g++
OUT    := build
PKG    := $(OUT)/package/addons
BIN    := $(PKG)/csrs/bin/linuxsteamrt64

# Your own settings (DEPLOY_HOST at least, for the deploy targets) go in
# local.mk, which git ignores. See docs/development.md. tools/uitest.py reads
# them with `make -s print-deploy`.
-include local.mk
DEPLOY_HOST ?=
DEPLOY_USER ?= cs2server
DEPLOY_HOME ?= /home/cs2server/csrs
DEPLOY_INSTANCE ?= main
DEPLOY_UNIT ?= csrs-$(DEPLOY_INSTANCE)
CSRS_REMOTE = runuser -u $(DEPLOY_USER) -- csrs server --home $(DEPLOY_HOME) --instance $(DEPLOY_INSTANCE)
WHEN ?= now
CRATE_VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
VERSION := $(CRATE_VERSION)+$(shell git rev-parse --short HEAD 2>/dev/null || echo dev)$(shell git diff --quiet HEAD 2>/dev/null || echo .dirty)

DEFINES := -DMETA_IS_SOURCE2 -DSE_CS2=25 -DSOURCE_ENGINE=25 -DGAME_DLL -DRAD_TELEMETRY_DISABLED \
	-D_LINUX -DLINUX -DPOSIX -DGNUC -DCOMPILER_GCC -DPLATFORM_64BITS -DX64BITS -D_FILE_OFFSET_BITS=64 \
	-D_GLIBCXX_USE_CXX11_ABI=0 -DHAVE_STDINT_H -DNDEBUG \
	-Dstricmp=strcasecmp -D_stricmp=strcasecmp -D_strnicmp=strncasecmp -Dstrnicmp=strncasecmp \
	-D_snprintf=snprintf -D_vsnprintf=vsnprintf -D_alloca=alloca -Dstrcmpi=strcasecmp \
	-DCSRS_VERSION='"$(CRATE_VERSION)"'

INCLUDES := -Ishim -I$(OUT)/proto -I$(SDK) -I$(SDK)/thirdparty/protobuf-3.21.8/src -I$(SDK)/public -I$(SDK)/public/engine2 \
	-I$(SDK)/public/mathlib -I$(SDK)/public/tier0 -I$(SDK)/public/entity2 -I$(SDK)/game/shared -I$(SDK)/common \
	-I$(MM)/core -I$(MM)/core/sourcehook -I$(MM)/third_party/khook/include

CXXFLAGS := -std=c++20 -O2 -g -fPIC -msse -mcx16 -mfpmath=sse -fno-strict-aliasing -fno-exceptions \
	-fno-threadsafe-statics -fvisibility=hidden -fvisibility-inlines-hidden -fno-gnu-unique \
	-fno-omit-frame-pointer -Wno-non-virtual-dtor -Wno-overloaded-virtual -Wno-register \
	-Wno-invalid-offsetof -Wno-class-memaccess -Wno-unknown-pragmas -Wno-deprecated-declarations

CXX_SRCS := shim/shim.cpp \
	$(SDK)/public/tier0/memoverride.cpp \
	$(SDK)/tier0_perproject/convar.cpp \
	$(SDK)/tier0_perproject/keyvalues3.cpp \
	$(SDK)/entity2/entitysystem.cpp \
	$(SDK)/entity2/entityidentity.cpp \
	$(SDK)/entity2/entitykeyvalues.cpp

PROTOC := $(SDK)/devtools/bin/linux/protoc
# The protobufs the SDK's headers include (and what those import).
PROTOS := network_connection networkbasetypes netmessages valveextensions source2_steam_stats
PROTO_H := $(PROTOS:%=$(OUT)/proto/%.pb.h)
PROTO_CC := $(PROTOS:%=$(OUT)/proto/%.pb.cc)

OBJS := $(patsubst %.cpp,$(OUT)/obj/%.o,$(CXX_SRCS)) $(PROTOS:%=$(OUT)/obj/proto/%.pb.o)
RUST_LIB := target/release/libcsrs_core.a

LIBS := $(SDK)/lib/linux64/interfaces.a $(SDK)/lib/linux64/mathlib.a $(SDK)/lib/linux64/release/libprotobuf.a \
	-L$(SDK)/lib/linux64 -ltier0 -lgcc_s -lpthread -ldl -lm -lrt

ifneq ($(filter deploy deploy-all deploy-supervisor,$(MAKECMDGOALS)),)
ifeq ($(strip $(DEPLOY_HOST)),)
$(error DEPLOY_HOST is not set. Put "DEPLOY_HOST = root@<your test server>" in local.mk, or pass it on the command line (make $(MAKECMDGOALS) DEPLOY_HOST=root@<host>))
endif
endif

.PHONY: all rust cli deploy deploy-all deploy-supervisor print-deploy release clean package addon workshop

all: $(BIN)/csrs.so package

rust:
	$(CARGO) build --release -p csrs-core

$(RUST_LIB): rust

$(OUT)/proto/%.pb.h $(OUT)/proto/%.pb.cc: $(SDK)/common/%.proto
	@mkdir -p $(OUT)/proto
	chmod +x $(PROTOC)
	$(PROTOC) -I$(SDK)/thirdparty/protobuf-3.21.8/src -I$(SDK)/common --cpp_out=$(OUT)/proto $<

$(OUT)/obj/proto/%.pb.o: $(OUT)/proto/%.pb.cc $(PROTO_H)
	@mkdir -p $(dir $@)
	$(CXX) $(CXXFLAGS) $(DEFINES) $(INCLUDES) -c $< -o $@

$(OUT)/obj/%.o: %.cpp shim/csrs_shim.h $(PROTO_H)
	@mkdir -p $(dir $@)
	$(CXX) $(CXXFLAGS) $(DEFINES) $(INCLUDES) -c $< -o $@

$(BIN)/csrs.so: $(OBJS) rust shim/exports.map
	@mkdir -p $(BIN)
	$(CXX) -shared -o $@ $(OBJS) $(RUST_LIB) $(LIBS) \
		-static-libstdc++ -static-libgcc -Wl,--version-script=shim/exports.map \
		-Wl,-z,defs -Wl,--as-needed

SDK_CRATES := csrs csrs-abi csrs-macros csrs-util csrs-perms

# The package layout the supervisor reads is `package` in crates/csrs-ipc/src/layout.rs;
# a test in crates/csrs-server/src/packages.rs checks this target writes it.
package: $(BIN)/csrs.so cli
	@mkdir -p $(PKG)/metamod $(PKG)/csrs/gamedata $(PKG)/csrs/sdk
	cp shim/csrs.vdf $(PKG)/metamod/csrs.vdf
	cp gamedata/gamedata.json $(PKG)/csrs/gamedata/gamedata.json
	rm -rf $(PKG)/csrs/sdk/*
	for c in $(SDK_CRATES); do mkdir -p $(PKG)/csrs/sdk/$$c && cp -r crates/$$c/Cargo.toml crates/$$c/src $(PKG)/csrs/sdk/$$c/ && if [ -f crates/$$c/build.rs ]; then cp crates/$$c/build.rs $(PKG)/csrs/sdk/$$c/; fi; done
	python3 tools/fix_sdk_manifests.py $(PKG)/csrs/sdk
	echo "$(VERSION)" > $(OUT)/package/VERSION
	cp LICENSE THIRD_PARTY.md $(OUT)/package/
	@mkdir -p $(OUT)/package/licenses
	cp $(SDK)/thirdparty/protobuf-3.21.8/LICENSE $(OUT)/package/licenses/protobuf.txt
	# The bundle: the supervisor that goes with this csrs.so.
	cp target/release/csrs $(OUT)/package/csrs

cli:
	$(CARGO) build --release -p csrs-cli

# The remote side of the deploys runs as root. Root unpacks what it gets on
# stdin into a fresh directory only it can write (mktemp -d), opens it for
# reaching (711) but not listing or changing, installs from there and
# removes it at the end; the server user reads the package and changes
# nothing in it. What goes into the server user's home is written as that
# user (runuser).
DEPLOY_STAGE = d=$$(mktemp -d /tmp/csrs-deploy.XXXXXX) && trap "rm -rf \"$$d\"" EXIT && tar --no-same-owner -C "$$d" -xf - && chmod -R u+rwX,go=rX "$$d" && chmod 711 "$$d"

deploy: all
	tar -C $(OUT) -cf - package | ssh $(DEPLOY_HOST) '$(DEPLOY_STAGE) && $(CSRS_REMOTE) upgrade --from "$$d/package" --when $(WHEN)'

deploy-all: all cli
	# The supervisor starts again even when the install failed; make fails then.
	tar -C $(OUT) -cf - package -C $(CURDIR)/target/release csrs | ssh $(DEPLOY_HOST) '$(DEPLOY_STAGE) && { systemctl stop $(DEPLOY_UNIT); install -m 755 "$$d/csrs" /usr/local/bin/csrs && $(CSRS_REMOTE) install --no-game --package "$$d/package"; s=$$?; systemctl start $(DEPLOY_UNIT); exit $$s; }'

deploy-supervisor: cli
	tar -C $(CURDIR)/target/release -cf - csrs | ssh $(DEPLOY_HOST) '$(DEPLOY_STAGE) && install -m 755 "$$d/csrs" /usr/local/bin/csrs && runuser -u $(DEPLOY_USER) -- install -m 755 /usr/local/bin/csrs $(DEPLOY_HOME)/packages/csrs/current/csrs && $(CSRS_REMOTE) reload'

# The deploy settings in effect (local.mk, then the defaults above), one NAME=value a line.
print-deploy:
	@printf '%s\n' DEPLOY_HOST=$(DEPLOY_HOST) DEPLOY_USER=$(DEPLOY_USER) DEPLOY_HOME=$(DEPLOY_HOME) DEPLOY_INSTANCE=$(DEPLOY_INSTANCE) 'CSRS_REMOTE=$(CSRS_REMOTE)'

RELEASE_URL ?=
release: all
	@mkdir -p $(OUT)/release
	tar -C $(OUT) -czf $(OUT)/release/csrs-$(VERSION).tar.gz package
	python3 tools/release_manifest.py "$(VERSION)" $(OUT)/release/csrs-$(VERSION).tar.gz "$(RELEASE_URL)" $(OUT)/release/latest.json
	@cat $(OUT)/release/latest.json; echo

addon:
	python3 tools/panorama/build_addon.py addon -o $(OUT)/csrs_ui/csrs_ui.vpk --out-dir $(OUT)/csrs_ui/game

# Needs STEAM_USER and a cached SteamCMD login (see addon/README.md).
workshop: addon
	tools/workshop_publish.sh "$(NOTE)"

clean:
	rm -rf $(OUT)
