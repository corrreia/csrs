// C ABI between the C++ shim (Metamod/KHook/s2sdk glue) and the Rust core.
// rs_*   : implemented in Rust, called by the shim.
// shim_* : implemented in the shim, called by Rust.
#pragma once
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

// ---- Rust callbacks ----------------------------------------------------------
bool rs_on_load(bool late, char *error, size_t maxlen);
void rs_on_unload(void);
void rs_on_all_plugins_loaded(void);
void rs_on_game_frame(bool simulating, bool first_tick, bool last_tick);
void rs_on_level_init(const char *map);
void rs_on_level_shutdown(void);
void rs_on_hibernation(bool hibernating);
void rs_on_events_ready(void);
void rs_on_client_connect(int slot, const char *name, uint64_t xuid);
void rs_on_client_put_in_server(int slot, const char *name, uint64_t xuid);
void rs_on_client_disconnect(int slot, int reason);
// Called for every console command dispatch (server console, rcon and clients).
// Return true to block the original command.
bool rs_on_dispatch_command(int slot, int argc, const char *const *argv, const char *arg_string);
void rs_on_game_event(const char *name, void *event);
// Pre-hook for every fired game event. Return true to block it.
bool rs_on_event_pre(const char *name, void *event);
enum { CSRS_ENTITY_CREATED = 1, CSRS_ENTITY_SPAWNED = 2, CSRS_ENTITY_DELETED = 3 };
// kind: CSRS_ENTITY_*.
void rs_on_entity(int kind, void *entity);
// Return true to block the damage.
bool rs_on_take_damage(void *victim, void *info);
// Return true to block the output.
bool rs_on_entity_output(const char *output, void *caller, void *activator, float delay);
// After the engine decided what each player receives this tick: bitvecs[i] is
// the CBitVec<16384> of entity indices transmitted to player slots[i].
void rs_on_check_transmit(const int *slots, void *const *bitvecs, int count);
// A client sent a usermessage to the server (e.g. custom HUD clicks). Return true to block.
bool rs_on_client_usermessage(int slot, int type, const void *data, uint32_t size);

// ---- Shim services -----------------------------------------------------------
void shim_con_print(const char *msg);
void shim_server_command(const char *cmd);
void shim_client_console_print(int slot, const char *msg);

float shim_curtime(void);
int shim_tickcount(void);
// Player slots the server has; CSRS_MAX_PLAYERS before the game is up.
enum { CSRS_MAX_PLAYERS = 64 };
int shim_max_clients(void);
const char *shim_map_name(void);

// Commands: registered commands are dispatched through rs_on_dispatch_command.
void *shim_register_command(const char *name, const char *help, uint64_t flags);
void shim_unregister_command(void *handle);

// Game events. Listening becomes possible after rs_on_events_ready().
bool shim_event_listen(const char *name);
bool shim_event_get_bool(void *ev, const char *key);
int shim_event_get_int(void *ev, const char *key);
uint64_t shim_event_get_uint64(void *ev, const char *key);
float shim_event_get_float(void *ev, const char *key);
const char *shim_event_get_string(void *ev, const char *key);
int shim_event_get_player_slot(void *ev, const char *key);
void *shim_event_get_player_pawn(void *ev, const char *key);
void shim_event_set_int(void *ev, const char *key, int value);
void shim_event_set_uint64(void *ev, const char *key, uint64_t value);
void shim_event_set_float(void *ev, const char *key, float value);
void shim_event_set_bool(void *ev, const char *key, bool value);
void shim_event_set_string(void *ev, const char *key, const char *value);
void shim_set_event_manager_vtable(void **vtable);

// Entities & schema.
void shim_set_entity_system_offset(int offset);
void *shim_entity_by_index(int index);
void *shim_entity_by_handle(uint32_t handle);
uint32_t shim_entity_handle(void *entity);
int shim_entity_index(void *entity);
const char *shim_entity_classname(void *entity);
// Iterate active entities: pass cursor=NULL to start; returns NULL when done.
void *shim_entity_iter(void *cursor, void **out_entity);
bool shim_schema_field(const char *class_name, const char *field, int32_t *out_offset);
// Size in bytes of a schema class, -1 if unknown.
// Is this entity's C++ class `class_name`, or derived from it?
bool shim_entity_is(void *entity, const char *class_name);
int shim_schema_class_size(const char *class_name);
void shim_state_changed(void *entity, int32_t field_offset, int vfunc_index);

// Players.
void shim_client_command(int slot, const char *cmd);
void shim_kick(int slot, const char *reason);
const char *shim_client_convar(int slot, const char *name);
bool shim_client_authenticated(int slot);
// Center-screen HTML via the show_survival_respawn_status event.
bool shim_print_center_html(int slot, const char *html, int duration);
void shim_set_legacy_listener_fn(void *fn);

// ConVars. type: CSRS_CONVAR_* (= csrs_abi::CONVAR_*); a bool's def is "1" or "0".
enum { CSRS_CONVAR_BOOL = 0, CSRS_CONVAR_INT = 1, CSRS_CONVAR_FLOAT = 2, CSRS_CONVAR_STRING = 3 };
bool shim_convar_get(const char *name, char *out, size_t outlen);
bool shim_convar_set(const char *name, const char *value);
void *shim_convar_create(const char *name, const char *help, uint64_t flags, int type, const char *def);
void shim_convar_destroy(void *handle);

// Entities.
void shim_accept_input(void *fn, void *entity, const char *input, void *activator, void *caller, const char *value);

// CheckTransmit post-hook (vtable index and player-slot offset from gamedata).
bool shim_hook_check_transmit(int vtable_index, int slot_offset);

// Function detours (addresses from gamedata).
bool shim_hook_take_damage(void *fn);
bool shim_hook_fire_output(void *fn);

// Voice: whether a receiver hears a sender (= csrs_abi::LISTEN_*).
enum { CSRS_LISTEN_DEFAULT = 0, CSRS_LISTEN_MUTE = 1, CSRS_LISTEN_HEAR = 2 };
void shim_voice_set_listen(int receiver, int sender, int mode);
void shim_voice_set_muted(int sender, bool muted);
void shim_voice_reset(int slot);

// Events (continued).
void shim_event_set_player(void *ev, const char *key, int slot);
void *shim_event_get_entity(void *ev, const char *key);
void shim_event_set_entity(void *ev, const char *key, void *entity);

// Entity names (targetname).
const char *shim_entity_name(void *entity);
void *shim_vscript_function(void *entity, const char *name);

// Traces (through the game's CNavPhysicsInterface; vtable found via RTTI by Rust).
typedef struct CsTraceResult
{
	void *entity;
	float start[3];
	float end[3];
	float normal[3];
	float hit_point[3];
	float fraction;
	uint64_t contents;
	int32_t hitbox_bone;
	bool start_in_solid;
	bool did_hit;
} CsTraceResult;
void shim_set_nav_physics_vtable(void **vtable);
// mins/maxs may be NULL for a line trace.
bool shim_trace(const float *start, const float *end, const float *mins, const float *maxs, void *ignore,
				uint64_t interacts_as, uint64_t interacts_with, uint64_t interacts_exclude, CsTraceResult *out);
uint64_t shim_point_contents(const float *pos, uint64_t mask);
bool shim_entity_aabb(void *entity, float *mins, float *maxs);

// World sounds (CBaseEntity::EmitSoundFilter from gamedata). Returns the sound event guid.
void shim_set_emit_sound_fn(void *fn);
uint32_t shim_emit_sound(int entity_index, const char *sound, float volume, float pitch, uint64_t recipients);

// Usermessages: `data` is a serialized protobuf for the message named `name`.
// recipients: bitmask of player slots.
bool shim_post_usermessage(const char *name, const uint8_t *data, size_t len, uint64_t recipients);

bool shim_dispatch_spawn_kv(void *spawn_fn, void *entity, const char *const *keys, const char *const *values, int count);
void shim_set_hud_vtable(void **vtable);
bool shim_hud_set_class(void *layout, int slot, const char *panel, const char *cls, int status);
bool shim_hud_set_text(void *layout, int slot, const char *panel, const char *var, const char *value, bool set);
int shim_hud_capture(void *layout, int slot, int set);
bool shim_hud_reset(void *layout, int slot);
// Class names interned on the layout; -1 if unknown.
int shim_hud_class_count(void *layout);
// After drawing: marks the layout's networked fields the shim writes as changed
// (vfunc_index: SetStateChanged from gamedata).
void shim_hud_mark_changed(void *layout, int vfunc_index);

#ifdef __cplusplus
}
#endif
