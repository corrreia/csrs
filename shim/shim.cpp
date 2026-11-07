// csrs C++ shim: the Metamod:Source plugin object, KHook hooks and the small
// amount of hl2sdk glue that is impractical from Rust. All logic lives in Rust.
#include <stdio.h>
#include <string.h>
#include <dlfcn.h>

#include <ISmmPlugin.h>
#include <eiface.h>
#include <iserver.h>
#include <igameevents.h>
#include <icvar.h>
#include <tier1/convar.h>
#include <schemasystem/schemasystem.h>
#include <entity2/entitysystem.h>
#include <engine/igameeventsystem.h>
#include <networksystem/inetworkmessages.h>
#include <networksystem/netmessage.h>
#include <google/protobuf/message_lite.h>
#include <variant.h>
#include <gametrace.h>
#include <irecipientfilter.h>
#include <vscript/ivscript.h>
#include <entity2/entitykeyvalues.h>
#include <vector>

#include "csrs_shim.h"

// The workspace version (the Makefile passes it from Cargo.toml).
#ifndef CSRS_VERSION
#define CSRS_VERSION "dev"
#endif

// ---------------------------------------------------------------------------
// Globals
// ---------------------------------------------------------------------------
static IVEngineServer2 *g_engine = nullptr;

// CS2 1.41.9.2 (2026-10-22) added IVEngineServer2::IsSpawnGroupLoadedForClient after
// MakeSpawnGroupActive without changing the interface version, so every later virtual moved one
// slot. The SDK csrs builds with has the old layout: calls and hooks past that point go through
// EngineSlot, which adds the shift found at load. GetAppID answers 730, and in the new layout it
// sits in GetClientSteamID's old slot, whose answer (a CSteamID pointer, 8-aligned, or null) can't
// be 730. The slot below GetAppID is SetTimescale in the new layout, so it is never probed.
static uint32_t g_engineShift = 0;

static uint32_t FindEngineShift(IVEngineServer2 *engine)
{
	int appId = KHook::GetVtableIndex(&IVEngineServer2::GetAppID);
	if (appId < 0)
		return 0;
	void **vtable = *reinterpret_cast<void ***>(engine);
	auto probe = reinterpret_cast<uint64 (*)(IVEngineServer2 *, CPlayerSlot)>(vtable[appId + 1]);
	return static_cast<uint32_t>(probe(engine, CPlayerSlot(0))) == 730 ? 1 : 0;
}

template <typename F> static uint32_t EngineSlot(F method)
{
	int i = KHook::GetVtableIndex(method);
	return static_cast<uint32_t>(i) + (i > KHook::GetVtableIndex(&IVEngineServer2::MakeSpawnGroupActive) ? g_engineShift : 0);
}
static ISource2Server *g_server = nullptr;
static ISource2GameClients *g_gameclients = nullptr;
static ISource2GameEntities *g_gameEntities = nullptr;
// Set from gamedata (shim_hook_check_transmit) before the hook is installed.
static int g_transmitSlotOffset = -1;
static IGameEventSystem *g_gameEventSystem = nullptr;
static INetworkMessages *g_networkMessages = nullptr;
static void *g_gameResourceService = nullptr;
static IGameEventManager2 *g_gameEventManager = nullptr;
static int g_entitySystemOffset = -1;
// False once Unload ran: csrs.so stays mapped (pinned), so late callbacks
// from the engine or KHook must become no-ops instead of touching Rust state.
static bool g_alive = false;

CGameEntitySystem *GameEntitySystem()
{
	if (!g_gameResourceService || g_entitySystemOffset < 0)
		return nullptr;
	return *reinterpret_cast<CGameEntitySystem **>(reinterpret_cast<uintptr_t>(g_gameResourceService) + g_entitySystemOffset);
}

class CsrsEventListener : public IGameEventListener2
{
public:
	void FireGameEvent(IGameEvent *event) override
	{
		if (event && g_alive)
			rs_on_game_event(event->GetName(), event);
	}
};
static CsrsEventListener g_eventListener;

class CsrsEntityListener : public IEntityListener
{
public:
	void OnEntityCreated(CEntityInstance *e) override
	{
		if (g_alive && e)
			rs_on_entity(CSRS_ENTITY_CREATED, e);
	}
	void OnEntitySpawned(CEntityInstance *e) override
	{
		if (g_alive && e)
			rs_on_entity(CSRS_ENTITY_SPAWNED, e);
	}
	void OnEntityDeleted(CEntityInstance *e) override
	{
		if (g_alive && e)
			rs_on_entity(CSRS_ENTITY_DELETED, e);
	}
};
static CsrsEntityListener g_entityListener;
static CGameEntitySystem *g_listenerAttachedTo = nullptr;

// Events blocked by a pre-hook: freed on the next frame (after the KHook chain is done with them).
static std::vector<IGameEvent *> g_pendingFree;

typedef IGameEventListener2 *(*GetLegacyGameEventListener_t)(CPlayerSlot slot);
static GetLegacyGameEventListener_t g_getLegacyListener = nullptr;

// Function detours. Objects are never destroyed (see Hooks).
struct IOOutputDesc
{
	const char *m_pName;
};
struct IOOutput
{
	void *vtable;
	void *m_pConnections;
	IOOutputDesc *m_pDesc;
};
static KHook::Return<int64> Hook_TakeDamage(void *victim, void *info, void *result)
{
	if (g_alive && rs_on_take_damage(victim, info))
		return {KHook::Action::Supersede, 1};
	return {KHook::Action::Ignore};
}
static KHook::Return<void> Hook_FireOutput(void *self, void *activator, void *caller, const void *value, float delay, void *u1, char *u2)
{
	if (!g_alive || !self)
		return {KHook::Action::Ignore};
	IOOutput *out = static_cast<IOOutput *>(self);
	const char *name = (out->m_pDesc && out->m_pDesc->m_pName) ? out->m_pDesc->m_pName : "";
	if (rs_on_entity_output(name, caller, activator, delay))
		return {KHook::Action::Supersede};
	return {KHook::Action::Ignore};
}
static KHook::Function<int64, void *, void *, void *> *g_takeDamageHook = nullptr;

static KHook::Return<void> Hook_CheckTransmit(ISource2GameEntities *, void **infos, uint32_t count, void *, void *, const void **, const uint16 *, uint32_t)
{
	if (!g_alive || !infos || count == 0)
		return {KHook::Action::Ignore};
	int slots[ABSOLUTE_PLAYER_LIMIT];
	void *bitvecs[ABSOLUTE_PLAYER_LIMIT];
	int n = 0;
	for (uint32_t i = 0; i < count && n < ABSOLUTE_PLAYER_LIMIT; i++)
	{
		char *info = static_cast<char *>(infos[i]);
		if (!info)
			continue;
		bitvecs[n] = *reinterpret_cast<void **>(info);
		slots[n] = *reinterpret_cast<int32_t *>(info + g_transmitSlotOffset);
		n++;
	}
	if (n > 0)
		rs_on_check_transmit(slots, bitvecs, n);
	return {KHook::Action::Ignore};
}
static KHook::Virtual<ISource2GameEntities, void, void **, uint32_t, void *, void *, const void **, const uint16 *, uint32_t> *g_checkTransmitHook = nullptr;
static int8_t g_listen[ABSOLUTE_PLAYER_LIMIT][ABSOLUTE_PLAYER_LIMIT] = {};
static bool g_voiceMuted[ABSOLUTE_PLAYER_LIMIT] = {};
static KHook::Function<void, void *, void *, void *, const void *, float, void *, char *> *g_fireOutputHook = nullptr;

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------
class CsrsPlugin : public ISmmPlugin, public IMetamodListener
{
public:
	CsrsPlugin();

	bool Load(PluginId id, ISmmAPI *ismm, char *error, size_t maxlen, bool late) override;
	bool Unload(char *error, size_t maxlen) override;
	void AllPluginsLoaded() override;

	void OnLevelInit(char const *pMapName, char const *pMapEntities, char const *pOldLevel,
					 char const *pLandmarkName, bool loadGame, bool background) override;
	void OnLevelShutdown() override;

	KHook::Return<void> Hook_GameFrame(ISource2Server *, bool simulating, bool bFirstTick, bool bLastTick);
	KHook::Return<void> Hook_ServerHibernationUpdate(ISource2Server *, bool hibernating);
	KHook::Return<bool> Hook_ClientConnect(ISource2GameClients *, CPlayerSlot slot, const char *pszName, uint64 xuid,
										   const char *pszNetworkID, bool unk1, CBufferString *pRejectReason);
	KHook::Return<void> Hook_ClientPutInServer(ISource2GameClients *, CPlayerSlot slot, char const *pszName, int type, uint64 xuid);
	KHook::Return<void> Hook_ClientDisconnect(ISource2GameClients *, CPlayerSlot slot, ENetworkDisconnectionReason reason,
											  const char *pszName, uint64 xuid, const char *pszNetworkID);
	KHook::Return<void> Hook_DispatchConCommand(ICvar *, ConCommandRef cmd, const CCommandContext &ctx, const CCommand &args);
	KHook::Return<int> Hook_LoadEventsFromFile(IGameEventManager2 *self, const char *filename, bool bSearchAll);
	KHook::Return<bool> Hook_FireEvent(IGameEventManager2 *self, IGameEvent *event, bool dontBroadcast);
	KHook::Return<bool> Hook_SetClientListening(IVEngineServer2 *self, CPlayerSlot receiver, CPlayerSlot sender, bool listen);
	KHook::Return<void> Hook_ClientSvcUserMessage(ISource2GameClients *, CPlayerSlot slot, int type, uint32 size, const void *buf);

	void HookEventManager(void **vtable);
	struct Hooks;

	const char *GetAuthor() override { return "csrs"; }
	const char *GetName() override { return "csrs"; }
	const char *GetDescription() override { return "Rust modding framework for CS2"; }
	const char *GetURL() override { return ""; }
	const char *GetLicense() override { return ""; }
	const char *GetVersion() override { return CSRS_VERSION; }
	const char *GetDate() override { return __DATE__; }
	const char *GetLogTag() override { return "CSRS"; }

private:
	Hooks *m_hooks = nullptr;
};

// Hook objects live on the heap and are never destroyed: KHook::Virtual's
// destructor calls into Metamod's KHook, which may already be gone at exit.
struct CsrsPlugin::Hooks
{
	Hooks(CsrsPlugin *p)
		: GameFrame(&ISource2Server::GameFrame, p, nullptr, &CsrsPlugin::Hook_GameFrame),
		  ServerHibernationUpdate(&ISource2Server::ServerHibernationUpdate, p, nullptr, &CsrsPlugin::Hook_ServerHibernationUpdate),
		  ClientConnect(&ISource2GameClients::ClientConnect, p, nullptr, &CsrsPlugin::Hook_ClientConnect),
		  ClientPutInServer(&ISource2GameClients::ClientPutInServer, p, nullptr, &CsrsPlugin::Hook_ClientPutInServer),
		  ClientDisconnect(&ISource2GameClients::ClientDisconnect, p, &CsrsPlugin::Hook_ClientDisconnect, nullptr),
		  DispatchConCommand(&ICvar::DispatchConCommand, p, &CsrsPlugin::Hook_DispatchConCommand, nullptr),
		  LoadEventsFromFile(&IGameEventManager2::LoadEventsFromFile, p, nullptr, &CsrsPlugin::Hook_LoadEventsFromFile),
		  FireEvent(&IGameEventManager2::FireEvent, p, &CsrsPlugin::Hook_FireEvent, nullptr),
		  SetClientListening(EngineSlot(&IVEngineServer2::SetClientListening), p, &CsrsPlugin::Hook_SetClientListening, nullptr),
		  ClientSvcUserMessage(&ISource2GameClients::ClientSvcUserMessage, p, &CsrsPlugin::Hook_ClientSvcUserMessage, nullptr)
	{
	}
	KHook::Virtual<ISource2Server, void, bool, bool, bool> GameFrame;
	KHook::Virtual<ISource2Server, void, bool> ServerHibernationUpdate;
	KHook::Virtual<ISource2GameClients, bool, CPlayerSlot, const char *, uint64, const char *, bool, CBufferString *> ClientConnect;
	KHook::Virtual<ISource2GameClients, void, CPlayerSlot, char const *, int, uint64> ClientPutInServer;
	KHook::Virtual<ISource2GameClients, void, CPlayerSlot, ENetworkDisconnectionReason, const char *, uint64, const char *> ClientDisconnect;
	KHook::Virtual<ICvar, void, ConCommandRef, const CCommandContext &, const CCommand &> DispatchConCommand;
	KHook::Virtual<IGameEventManager2, int, const char *, bool> LoadEventsFromFile;
	KHook::Virtual<IGameEventManager2, bool, IGameEvent *, bool> FireEvent;
	KHook::Virtual<IVEngineServer2, bool, CPlayerSlot, CPlayerSlot, bool> SetClientListening;
	KHook::Virtual<ISource2GameClients, void, CPlayerSlot, int, uint32, const void *> ClientSvcUserMessage;
	void *eventManagerFake = nullptr; // fake "instance" whose vptr is the manager vtable
	bool eventHookActive = false;
};

CsrsPlugin g_Plugin;
PLUGIN_EXPOSE(CsrsPlugin, g_Plugin);

CsrsPlugin::CsrsPlugin() {}

bool CsrsPlugin::Load(PluginId id, ISmmAPI *ismm, char *error, size_t maxlen, bool late)
{
	PLUGIN_SAVEVARS();

	if (!KHook::__exported__khook)
	{
		snprintf(error, maxlen, "csrs requires Metamod:Source with KHook (2.0 build 1467+)");
		return false;
	}

	GET_V_IFACE_CURRENT(GetEngineFactory, g_engine, IVEngineServer2, SOURCE2ENGINETOSERVER_INTERFACE_VERSION);
	GET_V_IFACE_CURRENT(GetEngineFactory, g_pCVar, ICvar, CVAR_INTERFACE_VERSION);
	GET_V_IFACE_CURRENT(GetEngineFactory, g_pSchemaSystem, ISchemaSystem, SCHEMASYSTEM_INTERFACE_VERSION);
	GET_V_IFACE_CURRENT(GetEngineFactory, g_gameEventSystem, IGameEventSystem, GAMEEVENTSYSTEM_INTERFACE_VERSION);
	GET_V_IFACE_CURRENT(GetEngineFactory, g_networkMessages, INetworkMessages, NETWORKMESSAGES_INTERFACE_VERSION);
	GET_V_IFACE_CURRENT(GetEngineFactory, g_pNetworkServerService, INetworkServerService, NETWORKSERVERSERVICE_INTERFACE_VERSION);
	GET_V_IFACE_CURRENT(GetEngineFactory, g_gameResourceService, void, GAMERESOURCESERVICESERVER_INTERFACE_VERSION);
	GET_V_IFACE_ANY(GetServerFactory, g_server, ISource2Server, SOURCE2SERVER_INTERFACE_VERSION);
	GET_V_IFACE_ANY(GetServerFactory, g_gameclients, ISource2GameClients, SOURCE2GAMECLIENTS_INTERFACE_VERSION);
	GET_V_IFACE_ANY(GetServerFactory, g_gameEntities, ISource2GameEntities, SOURCE2GAMEENTITIES_INTERFACE_VERSION);
	g_engineShift = FindEngineShift(g_engine);
	if (g_engineShift)
		META_CONPRINTF("[csrs] IVEngineServer2 has %u more virtual(s) than the SDK (CS2 1.41.9.2+); calls adjusted\n", g_engineShift);

	// Pin csrs.so: it is never unmapped, so anything that still points at
	// it after Unload (KHook trampolines on the current call stack, engine
	// callbacks) stays valid. Unload makes it inert instead.
	Dl_info self;
	if (dladdr(reinterpret_cast<void *>(&g_Plugin), &self) && self.dli_fname)
		dlopen(self.dli_fname, RTLD_NOW | RTLD_NOLOAD | RTLD_NODELETE);

	g_SMAPI->AddListener(this, this);

	g_gameEventManager = nullptr;
	m_hooks = new Hooks(this);
	m_hooks->GameFrame.Add(g_server);
	m_hooks->ServerHibernationUpdate.Add(g_server);
	m_hooks->ClientConnect.Add(g_gameclients);
	m_hooks->ClientPutInServer.Add(g_gameclients);
	m_hooks->ClientDisconnect.Add(g_gameclients);
	m_hooks->DispatchConCommand.Add(g_pCVar);
	m_hooks->SetClientListening.Add(g_engine);
	m_hooks->ClientSvcUserMessage.Add(g_gameclients);
	g_alive = true;

	META_CONVAR_REGISTER(FCVAR_RELEASE | FCVAR_GAMEDLL);

	return rs_on_load(late, error, maxlen);
}

bool CsrsPlugin::Unload(char *error, size_t maxlen)
{
	rs_on_unload();
	g_alive = false;

	if (g_gameEventManager)
		g_gameEventManager->RemoveListener(&g_eventListener);
	if (g_listenerAttachedTo && GameEntitySystem() == g_listenerAttachedTo)
		g_listenerAttachedTo->RemoveListenerEntity(&g_entityListener);
	g_listenerAttachedTo = nullptr;

	if (m_hooks)
	{
		m_hooks->GameFrame.Remove(g_server);
		m_hooks->ServerHibernationUpdate.Remove(g_server);
		m_hooks->ClientConnect.Remove(g_gameclients);
		m_hooks->ClientPutInServer.Remove(g_gameclients);
		m_hooks->ClientDisconnect.Remove(g_gameclients);
		m_hooks->DispatchConCommand.Remove(g_pCVar);
		m_hooks->SetClientListening.Remove(g_engine);
		m_hooks->ClientSvcUserMessage.Remove(g_gameclients);
		if (m_hooks->eventHookActive)
		{
			m_hooks->LoadEventsFromFile.RemoveGlobal(reinterpret_cast<IGameEventManager2 *>(&m_hooks->eventManagerFake));
			m_hooks->FireEvent.RemoveGlobal(reinterpret_cast<IGameEventManager2 *>(&m_hooks->eventManagerFake));
		}
		m_hooks = nullptr; // intentionally leaked, see Hooks
	}
	return true;
}

void CsrsPlugin::AllPluginsLoaded()
{
	if (g_alive)
		rs_on_all_plugins_loaded();
}

void CsrsPlugin::OnLevelInit(char const *pMapName, char const *, char const *, char const *, bool, bool)
{
	if (g_alive)
		rs_on_level_init(pMapName ? pMapName : "");
}

void CsrsPlugin::OnLevelShutdown()
{
	if (g_alive)
		rs_on_level_shutdown();
}

KHook::Return<bool> CsrsPlugin::Hook_FireEvent(IGameEventManager2 *self, IGameEvent *event, bool)
{
	if (!g_alive || !event)
		return {KHook::Action::Ignore};
	if (rs_on_event_pre(event->GetName(), event))
	{
		g_pendingFree.push_back(event);
		return {KHook::Action::Supersede, false};
	}
	return {KHook::Action::Ignore};
}

KHook::Return<bool> CsrsPlugin::Hook_SetClientListening(IVEngineServer2 *self, CPlayerSlot receiver, CPlayerSlot sender, bool listen)
{
	int r = receiver.Get(), s = sender.Get();
	if (!g_alive || r < 0 || s < 0 || r >= ABSOLUTE_PLAYER_LIMIT || s >= ABSOLUTE_PLAYER_LIMIT)
		return {KHook::Action::Ignore};
	int mode = g_listen[r][s];
	if (g_voiceMuted[s] || mode == CSRS_LISTEN_MUTE)
		return KHook::Recall(&IVEngineServer2::SetClientListening, KHook::Return<bool>{KHook::Action::Ignore, listen}, self, receiver, sender, false);
	if (mode == CSRS_LISTEN_HEAR)
		return KHook::Recall(&IVEngineServer2::SetClientListening, KHook::Return<bool>{KHook::Action::Ignore, listen}, self, receiver, sender, true);
	return {KHook::Action::Ignore};
}

KHook::Return<void> CsrsPlugin::Hook_ClientSvcUserMessage(ISource2GameClients *, CPlayerSlot slot, int type, uint32 size, const void *buf)
{
	if (g_alive && rs_on_client_usermessage(slot.Get(), type, buf, size))
		return {KHook::Action::Supersede};
	return {KHook::Action::Ignore};
}

// The engine stops running frames while the server is empty (sv_hibernate_when_empty):
// the supervisor must not take that for a hang.
KHook::Return<void> CsrsPlugin::Hook_ServerHibernationUpdate(ISource2Server *, bool hibernating)
{
	if (g_alive)
		rs_on_hibernation(hibernating);
	return {KHook::Action::Ignore};
}

KHook::Return<void> CsrsPlugin::Hook_GameFrame(ISource2Server *, bool simulating, bool bFirstTick, bool bLastTick)
{
	if (!g_alive)
		return {KHook::Action::Ignore};
	if (!g_pendingFree.empty() && g_gameEventManager)
	{
		for (IGameEvent *e : g_pendingFree)
			g_gameEventManager->FreeEvent(e);
		g_pendingFree.clear();
	}
	CGameEntitySystem *es = GameEntitySystem();
	if (es && es != g_listenerAttachedTo)
	{
		es->AddListenerEntity(&g_entityListener);
		g_listenerAttachedTo = es;
	}
	rs_on_game_frame(simulating, bFirstTick, bLastTick);
	return {KHook::Action::Ignore};
}

KHook::Return<bool> CsrsPlugin::Hook_ClientConnect(ISource2GameClients *, CPlayerSlot slot, const char *pszName, uint64 xuid,
													 const char *, bool, CBufferString *)
{
	if (!g_alive)
		return {KHook::Action::Ignore};
	rs_on_client_connect(slot.Get(), pszName ? pszName : "", xuid);
	return {KHook::Action::Ignore};
}

KHook::Return<void> CsrsPlugin::Hook_ClientPutInServer(ISource2GameClients *, CPlayerSlot slot, char const *pszName, int, uint64 xuid)
{
	if (!g_alive)
		return {KHook::Action::Ignore};
	rs_on_client_put_in_server(slot.Get(), pszName ? pszName : "", xuid);
	return {KHook::Action::Ignore};
}

KHook::Return<void> CsrsPlugin::Hook_ClientDisconnect(ISource2GameClients *, CPlayerSlot slot, ENetworkDisconnectionReason reason,
														const char *, uint64, const char *)
{
	if (!g_alive)
		return {KHook::Action::Ignore};
	rs_on_client_disconnect(slot.Get(), (int)reason);
	return {KHook::Action::Ignore};
}

KHook::Return<void> CsrsPlugin::Hook_DispatchConCommand(ICvar *, ConCommandRef, const CCommandContext &ctx, const CCommand &args)
{
	if (!g_alive)
		return {KHook::Action::Ignore};
	int argc = args.ArgC();
	if (argc <= 0)
		return {KHook::Action::Ignore};

	bool block = rs_on_dispatch_command(ctx.GetPlayerSlot().Get(), argc, args.ArgV(), args.ArgS());
	return {block ? KHook::Action::Supersede : KHook::Action::Ignore};
}

KHook::Return<int> CsrsPlugin::Hook_LoadEventsFromFile(IGameEventManager2 *self, const char *, bool)
{
	if (!g_alive)
		return {KHook::Action::Ignore};
	if (!g_gameEventManager && self)
	{
		g_gameEventManager = self;
		rs_on_events_ready();
	}
	return {KHook::Action::Ignore};
}

void CsrsPlugin::HookEventManager(void **vtable)
{
	if (!m_hooks || m_hooks->eventHookActive || !vtable)
		return;
	m_hooks->eventManagerFake = vtable;
	m_hooks->LoadEventsFromFile.AddGlobal(reinterpret_cast<IGameEventManager2 *>(&m_hooks->eventManagerFake));
	m_hooks->FireEvent.AddGlobal(reinterpret_cast<IGameEventManager2 *>(&m_hooks->eventManagerFake));
	m_hooks->eventHookActive = true;
}

// ---------------------------------------------------------------------------
// Shim services
// ---------------------------------------------------------------------------
extern "C" {

void shim_con_print(const char *msg) { META_CONPRINT(msg); }
void shim_server_command(const char *cmd) { g_engine->ServerCommand(cmd); }
void shim_client_console_print(int slot, const char *msg) { g_engine->ClientPrintf(CPlayerSlot(slot), msg); }

static CGlobalVars *Globals()
{
	INetworkGameServer *server = g_pNetworkServerService ? g_pNetworkServerService->GetIGameServer() : nullptr;
	return server ? server->GetGlobals() : nullptr;
}

float shim_curtime(void)
{
	CGlobalVars *g = Globals();
	return g ? g->curtime : 0.0f;
}

int shim_tickcount(void)
{
	CGlobalVars *g = Globals();
	return g ? g->tickcount : 0;
}

int shim_max_clients(void)
{
	CGlobalVars *g = Globals();
	return g ? g->maxClients : 64;
}

const char *shim_map_name(void)
{
	CGlobalVars *g = Globals();
	return g ? g->mapname.ToCStr() : "";
}

// Registered commands only need to exist so the engine knows them (help,
// completion, "unknown command" suppression). Execution is routed through
// the DispatchConCommand hook, which hands everything to Rust.
static void DummyCommandCallback(const CCommandContext &, const CCommand &) {}

void *shim_register_command(const char *name, const char *help, uint64_t flags)
{
	char *nameCopy = strdup(name);
	char *helpCopy = strdup(help ? help : "");
	ConCommand *cmd = new ConCommand(nameCopy, DummyCommandCallback, helpCopy, flags | FCVAR_RELEASE | FCVAR_CLIENT_CAN_EXECUTE);
	return cmd;
}

void shim_unregister_command(void *handle)
{
	ConCommand *cmd = static_cast<ConCommand *>(handle);
	// META_CONVAR_REGISTER made Metamod record this command for our plugin.
	// Unregister through Metamod so it drops its pointer (otherwise it touches
	// the freed object when csrs unloads and corrupts the heap), then
	// invalidate so the destructor doesn't unregister a second time.
	if (g_SMAPI && g_PLAPI)
		g_SMAPI->UnregisterConCommand(g_PLAPI, cmd);
	cmd->InvalidateRef();
	delete cmd;
}

bool shim_event_listen(const char *name)
{
	if (!g_gameEventManager)
		return false;
	if (g_gameEventManager->FindListener(&g_eventListener, name))
		return true;
	return g_gameEventManager->AddListener(&g_eventListener, name, true);
}

#define EVENT(ev) static_cast<IGameEvent *>(ev)
bool shim_event_get_bool(void *ev, const char *key) { return EVENT(ev)->GetBool(GameEventKeySymbol_t(key)); }
int shim_event_get_int(void *ev, const char *key) { return EVENT(ev)->GetInt(GameEventKeySymbol_t(key)); }
uint64_t shim_event_get_uint64(void *ev, const char *key) { return EVENT(ev)->GetUint64(GameEventKeySymbol_t(key)); }
float shim_event_get_float(void *ev, const char *key) { return EVENT(ev)->GetFloat(GameEventKeySymbol_t(key)); }
const char *shim_event_get_string(void *ev, const char *key) { return EVENT(ev)->GetString(GameEventKeySymbol_t(key)); }
int shim_event_get_player_slot(void *ev, const char *key) { return EVENT(ev)->GetPlayerSlot(GameEventKeySymbol_t(key)).Get(); }
void *shim_event_get_player_pawn(void *ev, const char *key) { return EVENT(ev)->GetPlayerPawn(GameEventKeySymbol_t(key)); }
void shim_event_set_int(void *ev, const char *key, int value) { EVENT(ev)->SetInt(GameEventKeySymbol_t(key), value); }
void shim_event_set_uint64(void *ev, const char *key, uint64_t value) { EVENT(ev)->SetUint64(GameEventKeySymbol_t(key), value); }
void shim_event_set_float(void *ev, const char *key, float value) { EVENT(ev)->SetFloat(GameEventKeySymbol_t(key), value); }
void shim_event_set_bool(void *ev, const char *key, bool value) { EVENT(ev)->SetBool(GameEventKeySymbol_t(key), value); }
void shim_event_set_string(void *ev, const char *key, const char *value) { EVENT(ev)->SetString(GameEventKeySymbol_t(key), value); }
#undef EVENT

void shim_set_event_manager_vtable(void **vtable) { g_Plugin.HookEventManager(vtable); }

void shim_set_entity_system_offset(int offset) { g_entitySystemOffset = offset; }

void *shim_entity_by_index(int index)
{
	CGameEntitySystem *es = GameEntitySystem();
	if (!es || index < 0)
		return nullptr;
	return es->GetEntityInstance(CEntityIndex(index));
}

void *shim_entity_by_handle(uint32_t handle)
{
	CGameEntitySystem *es = GameEntitySystem();
	if (!es)
		return nullptr;
	return es->GetEntityInstance(CEntityHandle(handle));
}

uint32_t shim_entity_handle(void *entity)
{
	if (!entity)
		return INVALID_EHANDLE_INDEX;
	return static_cast<CEntityInstance *>(entity)->GetRefEHandle().ToInt();
}

int shim_entity_index(void *entity)
{
	if (!entity)
		return -1;
	return static_cast<CEntityInstance *>(entity)->GetEntityIndex().Get();
}

const char *shim_entity_classname(void *entity)
{
	if (!entity)
		return "";
	const char *name = static_cast<CEntityInstance *>(entity)->GetClassname();
	return name ? name : "";
}

void *shim_entity_iter(void *cursor, void **out_entity)
{
	CEntityIdentity *ident;
	if (!cursor)
	{
		CGameEntitySystem *es = GameEntitySystem();
		ident = es ? es->m_EntityList.m_pFirstActiveEntity : nullptr;
	}
	else
		ident = static_cast<CEntityIdentity *>(cursor)->m_pNext;
	*out_entity = ident ? ident->m_pInstance : nullptr;
	return ident;
}

static bool FindField(CSchemaClassInfo *info, const char *field, int32_t base, int32_t *out, int depth)
{
	if (!info || depth > 32)
		return false;
	for (int i = 0; i < info->m_nFieldCount; i++)
	{
		const SchemaClassFieldData_t &f = info->m_pFields[i];
		if (f.m_pszName && strcmp(f.m_pszName, field) == 0)
		{
			*out = base + f.m_nSingleInheritanceOffset;
			return true;
		}
	}
	for (int i = 0; i < info->m_nBaseClassCount; i++)
	{
		const SchemaBaseClassInfoData_t &b = info->m_pBaseClasses[i];
		if (FindField(b.m_pClass, field, base + (int32_t)b.m_nOffset, out, depth + 1))
			return true;
	}
	return false;
}

static CSchemaClassInfo *FindClass(const char *class_name)
{
	if (!g_pSchemaSystem)
		return nullptr;
	CSchemaSystemTypeScope *scope = g_pSchemaSystem->FindTypeScopeForModule("libserver.so");
	CSchemaClassInfo *info = scope ? scope->FindDeclaredClass(class_name).Get() : nullptr;
	if (!info)
	{
		// Some classes (CTakeDamageInfo, CInButtonState, ...) live in the global scope.
		CSchemaSystemTypeScope *global = g_pSchemaSystem->GlobalTypeScope();
		info = global ? global->FindDeclaredClass(class_name).Get() : nullptr;
	}
	return info;
}

int shim_schema_class_size(const char *class_name)
{
	CSchemaClassInfo *info = FindClass(class_name);
	return info ? info->m_nSize : -1;
}

bool shim_schema_field(const char *class_name, const char *field, int32_t *out_offset)
{
	return FindField(FindClass(class_name), field, 0, out_offset, 0);
}

// What an entity's state-changed virtual takes: the byte offsets of the fields that changed.
// The layout is not in the SDK headers. It comes from community reverse engineering of the
// engine (public research by Metamod plugin authors such as CS2Fixes); the asserts pin it.
struct CsStateChange
{
	int32_t size = 0;
	CUtlVector<uint32_t> offsets;
	const char *field_name = nullptr;
	const char *file_name = nullptr;
	uint32_t unknown_30 = UINT32_MAX;
	uint32_t array_index = UINT32_MAX;
	uint32_t path_index = UINT32_MAX;
	uint16_t unknown_3c = 0;
};
static_assert(sizeof(CsStateChange) == 0x40);
static_assert(offsetof(CsStateChange, size) == 0x00);
static_assert(offsetof(CsStateChange, offsets) == 0x08);
static_assert(offsetof(CsStateChange, field_name) == 0x20);
static_assert(offsetof(CsStateChange, file_name) == 0x28);
static_assert(offsetof(CsStateChange, unknown_30) == 0x30);
static_assert(offsetof(CsStateChange, array_index) == 0x34);
static_assert(offsetof(CsStateChange, path_index) == 0x38);
static_assert(offsetof(CsStateChange, unknown_3c) == 0x3c);

void shim_state_changed(void *entity, int32_t field_offset, int vfunc_index)
{
	if (!entity || vfunc_index < 0)
		return;
	CsStateChange change;
	change.offsets.AddToTail((uint32_t)field_offset);
	void **vtable = *reinterpret_cast<void ***>(entity);
	reinterpret_cast<void (*)(void *, CsStateChange *)>(vtable[vfunc_index])(entity, &change);
}

void shim_client_command(int slot, const char *cmd) { g_engine->ClientCommand(CPlayerSlot(slot), "%s", cmd); }

void shim_kick(int slot, const char *reason)
{
	void **vtable = *reinterpret_cast<void ***>(g_engine);
	auto kick = reinterpret_cast<void (*)(IVEngineServer2 *, CPlayerSlot, const char *, ENetworkDisconnectionReason)>(vtable[EngineSlot(&IVEngineServer2::KickClient)]);
	kick(g_engine, CPlayerSlot(slot), reason ? reason : "", NETWORK_DISCONNECT_KICKED);
}

const char *shim_client_convar(int slot, const char *name)
{
	const char *v = g_engine->GetClientConVarValue(CPlayerSlot(slot), name);
	return v ? v : "";
}

bool shim_client_authenticated(int slot)
{
	void **vtable = *reinterpret_cast<void ***>(g_engine);
	auto authenticated = reinterpret_cast<bool (*)(IVEngineServer2 *, CPlayerSlot)>(vtable[EngineSlot(&IVEngineServer2::IsClientFullyAuthenticated)]);
	return authenticated(g_engine, CPlayerSlot(slot));
}

void shim_set_legacy_listener_fn(void *fn) { g_getLegacyListener = reinterpret_cast<GetLegacyGameEventListener_t>(fn); }

bool shim_print_center_html(int slot, const char *html, int duration)
{
	if (!g_gameEventManager || !g_getLegacyListener)
		return false;
	IGameEventListener2 *listener = g_getLegacyListener(CPlayerSlot(slot));
	if (!listener)
		return false;
	IGameEvent *ev = g_gameEventManager->CreateEvent("show_survival_respawn_status", true);
	if (!ev)
		return false;
	ev->SetString(GameEventKeySymbol_t("loc_token"), html);
	ev->SetInt(GameEventKeySymbol_t("duration"), duration);
	ev->SetPlayer(GameEventKeySymbol_t("userid"), CPlayerSlot(slot));
	listener->FireGameEvent(ev);
	g_gameEventManager->FreeEvent(ev);
	return true;
}

bool shim_convar_get(const char *name, char *out, size_t outlen)
{
	ConVarRefAbstract ref(name);
	if (!ref.IsValidRef())
		return false;
	CUtlString v = ref.GetString();
	snprintf(out, outlen, "%s", v.Get() ? v.Get() : "");
	return true;
}

bool shim_convar_set(const char *name, const char *value)
{
	ConVarRefAbstract ref(name);
	if (!ref.IsValidRef())
		return false;
	return ref.SetString(CUtlString(value));
}

struct CsConVar
{
	int type;
	ConVarRefAbstract *ref;
};

void *shim_convar_create(const char *name, const char *help, uint64_t flags, int type, const char *def)
{
	const char *n = strdup(name);
	const char *h = strdup(help ? help : "");
	flags |= FCVAR_RELEASE;
	ConVarRefAbstract *ref = nullptr;
	switch (type)
	{
		case CSRS_CONVAR_BOOL: ref = new CConVar<bool>(n, flags, h, def && strcmp(def, "1") == 0); break;
		case CSRS_CONVAR_INT: ref = new CConVar<int>(n, flags, h, def ? atoi(def) : 0); break;
		case CSRS_CONVAR_FLOAT: ref = new CConVar<float>(n, flags, h, def ? (float)atof(def) : 0.0f); break;
		default: ref = new CConVar<CUtlString>(n, flags, h, CUtlString(def ? def : "")); break;
	}
	return new CsConVar{type, ref};
}

void shim_convar_destroy(void *handle)
{
	CsConVar *cv = static_cast<CsConVar *>(handle);
	// Same as commands: let Metamod drop its pointer, then destroy without a second unregister.
	if (g_SMAPI && g_PLAPI)
		g_SMAPI->UnregisterConVar(g_PLAPI, cv->ref);
	switch (cv->type)
	{
		case CSRS_CONVAR_BOOL: delete static_cast<CConVar<bool> *>(cv->ref); break;
		case CSRS_CONVAR_INT: delete static_cast<CConVar<int> *>(cv->ref); break;
		case CSRS_CONVAR_FLOAT: delete static_cast<CConVar<float> *>(cv->ref); break;
		default: delete static_cast<CConVar<CUtlString> *>(cv->ref); break;
	}
	delete cv;
}

void shim_accept_input(void *fn, void *entity, const char *input, void *activator, void *caller, const char *value)
{
	typedef void (*AcceptInput_t)(void *, const char *, void *, void *, variant_t *, int, void *);
	variant_t v(value ? value : "");
	reinterpret_cast<AcceptInput_t>(fn)(entity, input, activator, caller, &v, 0, nullptr);
}

bool shim_hook_check_transmit(int vtable_index, int slot_offset)
{
	if (g_checkTransmitHook)
		return true;
	if (!g_gameEntities || vtable_index < 0)
		return false;
	g_transmitSlotOffset = slot_offset;
	g_checkTransmitHook = new KHook::Virtual<ISource2GameEntities, void, void **, uint32_t, void *, void *, const void **, const uint16 *, uint32_t>(
		(std::uint32_t)vtable_index, nullptr, &Hook_CheckTransmit);
	g_checkTransmitHook->Add(g_gameEntities);
	return true;
}

bool shim_hook_take_damage(void *fn)
{
	if (!fn || g_takeDamageHook)
		return g_takeDamageHook != nullptr;
	g_takeDamageHook = new KHook::Function<int64, void *, void *, void *>(
		reinterpret_cast<int64 (*)(void *, void *, void *)>(fn), &Hook_TakeDamage, nullptr);
	return true;
}

bool shim_hook_fire_output(void *fn)
{
	if (!fn || g_fireOutputHook)
		return g_fireOutputHook != nullptr;
	g_fireOutputHook = new KHook::Function<void, void *, void *, void *, const void *, float, void *, char *>(
		reinterpret_cast<void (*)(void *, void *, void *, const void *, float, void *, char *)>(fn), &Hook_FireOutput, nullptr);
	return true;
}

void shim_voice_set_listen(int receiver, int sender, int mode)
{
	if (receiver >= 0 && sender >= 0 && receiver < ABSOLUTE_PLAYER_LIMIT && sender < ABSOLUTE_PLAYER_LIMIT)
		g_listen[receiver][sender] = (int8_t)mode;
}

void shim_voice_set_muted(int sender, bool muted)
{
	if (sender >= 0 && sender < ABSOLUTE_PLAYER_LIMIT)
		g_voiceMuted[sender] = muted;
}

void shim_voice_reset(int slot)
{
	if (slot < 0 || slot >= ABSOLUTE_PLAYER_LIMIT)
		return;
	g_voiceMuted[slot] = false;
	for (int i = 0; i < ABSOLUTE_PLAYER_LIMIT; i++)
	{
		g_listen[slot][i] = CSRS_LISTEN_DEFAULT;
		g_listen[i][slot] = CSRS_LISTEN_DEFAULT;
	}
}

void shim_event_set_player(void *ev, const char *key, int slot)
{
	static_cast<IGameEvent *>(ev)->SetPlayer(GameEventKeySymbol_t(key), CPlayerSlot(slot));
}

void *shim_event_get_entity(void *ev, const char *key) { return static_cast<IGameEvent *>(ev)->GetEntity(GameEventKeySymbol_t(key)); }

void shim_event_set_entity(void *ev, const char *key, void *entity)
{
	static_cast<IGameEvent *>(ev)->SetEntity(GameEventKeySymbol_t(key), static_cast<CEntityInstance *>(entity));
}

const char *shim_entity_name(void *entity)
{
	CEntityInstance *e = static_cast<CEntityInstance *>(entity);
	if (!e || !e->m_pEntity)
		return "";
	const char *n = e->m_pEntity->m_name.String();
	return n ? n : "";
}

// Looks up a VScript binding ("SetEntityName", "SetGravity", ...) on the entity's script class
// chain and returns the native function. Member bindings may encode a vtable index (Itanium: odd
// value = 1 + index * 8), which is resolved against this entity's vtable.
void *shim_vscript_function(void *entity, const char *name)
{
	CEntityInstance *e = static_cast<CEntityInstance *>(entity);
	if (!e || !name)
		return nullptr;
	for (ScriptClassDesc_t *desc = e->GetScriptDesc(); desc; desc = desc->m_pBaseDesc)
	{
		FOR_EACH_VEC(desc->m_FunctionBindings, i)
		{
			const ScriptFunctionBinding_t &b = desc->m_FunctionBindings[i];
			if (!b.m_desc.m_pszScriptName || strcmp(b.m_desc.m_pszScriptName, name) != 0)
				continue;
			uintptr_t f = reinterpret_cast<uintptr_t>(b.m_pFunction);
			if (f & 1)
				return (*reinterpret_cast<void ***>(e))[(f - 1) / sizeof(void *)];
			return b.m_pFunction;
		}
	}
	return nullptr;
}

// Minimal declaration of the game's nav physics interface (vtable layout).
class CsNavPhysics
{
public:
	virtual ~CsNavPhysics() = 0;
	virtual void TraceLineIgnore(const Vector &, const Vector &, void *, uint64, uint8, uint8, CGameTrace *) = 0;
	virtual void TraceLineFilter(const Vector &, const Vector &, CTraceFilter *, CGameTrace *) = 0;
	virtual void TraceShapeIgnore(const Ray_t &, const Vector &, const Vector &, void *, uint64, uint8, uint8, CGameTrace *) = 0;
	virtual void TraceShapeFilter(const Ray_t &ray, const Vector &start, const Vector &end, CTraceFilter *filter, CGameTrace *trace) = 0;
	virtual uint64 PointContents(const Vector *pos, uint64 mask) = 0;
	virtual bool CheckAreaOverlappingEntity(const void *, const void *, bool) = 0;
	virtual void GetEntityWorldSpaceAABB(const void *entity, Vector *mins, Vector *maxs) = 0;
};
static void *g_navPhysicsVtable = nullptr;
void shim_set_nav_physics_vtable(void **vtable) { g_navPhysicsVtable = vtable; }
static CsNavPhysics *NavPhysics() { return g_navPhysicsVtable ? reinterpret_cast<CsNavPhysics *>(&g_navPhysicsVtable) : nullptr; }

static int32_t SchemaOffset(const char *cls, const char *field)
{
	int32_t off = -1;
	return shim_schema_field(cls, field, &off) ? off : -1;
}

// Plugins read it as csrs_abi::TraceResult (#[repr(C)], checked there too).
static_assert(sizeof(CsTraceResult) == 80);
static_assert(offsetof(CsTraceResult, start) == 8);
static_assert(offsetof(CsTraceResult, fraction) == 56);
static_assert(offsetof(CsTraceResult, contents) == 64);
static_assert(offsetof(CsTraceResult, hitbox_bone) == 72);
static_assert(offsetof(CsTraceResult, start_in_solid) == 76);
static_assert(offsetof(CsTraceResult, did_hit) == 77);

bool shim_trace(const float *start, const float *end, const float *mins, const float *maxs, void *ignore,
				uint64_t interacts_as, uint64_t interacts_with, uint64_t interacts_exclude, CsTraceResult *out)
{
	CsNavPhysics *nav = NavPhysics();
	if (!nav || !out)
		return false;
	CEntityInstance *pIgnore = static_cast<CEntityInstance *>(ignore);
	CEntityInstance *pOwner = nullptr;
	uint16 hierarchy = 0xFFFF;
	if (pIgnore)
	{
		static int32_t ownerOff = SchemaOffset("CBaseEntity", "m_hOwnerEntity");
		static int32_t collOff = SchemaOffset("CBaseEntity", "m_pCollision");
		static int32_t attrOff = SchemaOffset("CCollisionProperty", "m_collisionAttribute");
		static int32_t hierOff = SchemaOffset("VPhysicsCollisionAttribute_t", "m_nHierarchyId");
		CGameEntitySystem *es = GameEntitySystem();
		if (ownerOff >= 0 && es)
			pOwner = es->GetEntityInstance(*reinterpret_cast<CEntityHandle *>(reinterpret_cast<uintptr_t>(pIgnore) + ownerOff));
		if (collOff >= 0 && attrOff >= 0 && hierOff >= 0)
		{
			uint8_t *coll = *reinterpret_cast<uint8_t **>(reinterpret_cast<uintptr_t>(pIgnore) + collOff);
			if (coll)
				hierarchy = *reinterpret_cast<uint16 *>(coll + attrOff + hierOff);
		}
	}
	CTraceFilter filter(pIgnore, pOwner, hierarchy, interacts_with, COLLISION_GROUP_DEFAULT, true);
	filter.m_nInteractsAs = interacts_as;
	filter.m_nInteractsExclude = interacts_exclude;
	Vector vStart(start[0], start[1], start[2]), vEnd(end[0], end[1], end[2]);
	CGameTrace trace;
	if (mins && maxs)
	{
		Ray_t ray(Vector(mins[0], mins[1], mins[2]), Vector(maxs[0], maxs[1], maxs[2]));
		nav->TraceShapeFilter(ray, vStart, vEnd, &filter, &trace);
	}
	else
	{
		Ray_t ray;
		nav->TraceShapeFilter(ray, vStart, vEnd, &filter, &trace);
	}
	out->entity = trace.m_pEnt;
	out->start[0] = trace.m_vStartPos.x; out->start[1] = trace.m_vStartPos.y; out->start[2] = trace.m_vStartPos.z;
	out->end[0] = trace.m_vEndPos.x; out->end[1] = trace.m_vEndPos.y; out->end[2] = trace.m_vEndPos.z;
	out->normal[0] = trace.m_vHitNormal.x; out->normal[1] = trace.m_vHitNormal.y; out->normal[2] = trace.m_vHitNormal.z;
	out->hit_point[0] = trace.m_vHitPoint.x; out->hit_point[1] = trace.m_vHitPoint.y; out->hit_point[2] = trace.m_vHitPoint.z;
	out->fraction = trace.m_flFraction;
	out->contents = trace.m_nContents;
	out->hitbox_bone = trace.m_nHitboxBoneIndex;
	out->start_in_solid = trace.m_bStartInSolid;
	out->did_hit = trace.DidHit();
	return true;
}

uint64_t shim_point_contents(const float *pos, uint64_t mask)
{
	CsNavPhysics *nav = NavPhysics();
	if (!nav)
		return 0;
	Vector v(pos[0], pos[1], pos[2]);
	return nav->PointContents(&v, mask);
}

bool shim_entity_aabb(void *entity, float *mins, float *maxs)
{
	CsNavPhysics *nav = NavPhysics();
	if (!nav || !entity)
		return false;
	Vector a, b;
	nav->GetEntityWorldSpaceAABB(entity, &a, &b);
	mins[0] = a.x; mins[1] = a.y; mins[2] = a.z;
	maxs[0] = b.x; maxs[1] = b.y; maxs[2] = b.z;
	return true;
}

// The engine's sound call takes a recipient filter, an entity and these parameters, and returns
// a handle. As with CsStateChange, the layouts come from community reverse engineering of the
// engine, and the asserts pin them.
struct CsSoundParams
{
	const char *name = nullptr;
	Vector origin{0, 0, 0};
	float volume = 1.0f;
	float delay = 0.0f;
	CEntityIndex speaker{-1};
	uint32 guid = 0;
	CEntityIndex soundscape{0};
	uint16 pitch = 100; // percent
	uint8 flags = 0;
};
static_assert(sizeof(CsSoundParams) == 0x30);
static_assert(offsetof(CsSoundParams, name) == 0x00);
static_assert(offsetof(CsSoundParams, origin) == 0x08);
static_assert(offsetof(CsSoundParams, volume) == 0x14);
static_assert(offsetof(CsSoundParams, delay) == 0x18);
static_assert(offsetof(CsSoundParams, speaker) == 0x1c);
static_assert(offsetof(CsSoundParams, guid) == 0x20);
static_assert(offsetof(CsSoundParams, soundscape) == 0x24);
static_assert(offsetof(CsSoundParams, pitch) == 0x28);
static_assert(offsetof(CsSoundParams, flags) == 0x2a);

struct CsSoundHandle
{
	uint32 guid;
	uint64 stack_hash;
	uint64 reserved;
};
static_assert(sizeof(CsSoundHandle) == 0x18);
static_assert(offsetof(CsSoundHandle, guid) == 0x00);
static_assert(offsetof(CsSoundHandle, stack_hash) == 0x08);
static_assert(offsetof(CsSoundHandle, reserved) == 0x10);

// Sends to the player slots set in a 64-bit mask. The fields after `players` mirror the
// engine's own filter class, which has one virtual more than IRecipientFilter.
class CsSlotFilter : public IRecipientFilter
{
public:
	explicit CsSlotFilter(uint64 mask)
	{
		for (int slot = 0; mask; slot++, mask >>= 1)
			if (mask & 1)
				players.Set(slot);
	}
	NetChannelBufType_t GetNetworkBufType() const override { return buf_type; }
	bool IsInitMessage() const override { return init_message; }
	const CPlayerBitVec &GetRecipients() const override { return players; }
	CPlayerSlot GetPredictedPlayerSlot() const override { return excluded; }
	virtual CPlayerSlot ExcludedSlot() const { return excluded; }

	CPlayerBitVec players;
	CPlayerSlot excluded{-1};
	NetChannelBufType_t buf_type = BUF_RELIABLE;
	bool init_message = false;
	bool keep_prediction = false;
};
static_assert(sizeof(CsSlotFilter) == 0x18);
static_assert(offsetof(CsSlotFilter, players) == 0x08);
static_assert(offsetof(CsSlotFilter, excluded) == 0x10);
static_assert(offsetof(CsSlotFilter, buf_type) == 0x14);
static_assert(offsetof(CsSlotFilter, init_message) == 0x15);
static_assert(offsetof(CsSlotFilter, keep_prediction) == 0x16);

typedef CsSoundHandle (*EmitSoundFilter_t)(IRecipientFilter &filter, CEntityIndex ent, const CsSoundParams &params);
static EmitSoundFilter_t g_emitSound = nullptr;
void shim_set_emit_sound_fn(void *fn) { g_emitSound = reinterpret_cast<EmitSoundFilter_t>(fn); }

uint32_t shim_emit_sound(int entity_index, const char *sound, float volume, float pitch, uint64_t recipients)
{
	if (!g_emitSound || !sound)
		return 0;
	CsSlotFilter filter(recipients);
	CsSoundParams params;
	params.name = sound;
	params.volume = volume;
	params.pitch = (uint16)(pitch * 100.0f);
	return g_emitSound(filter, CEntityIndex(entity_index), params).guid;
}

bool shim_post_usermessage(const char *name, const uint8_t *data, size_t len, uint64_t recipients)
{
	if (!g_networkMessages || !g_gameEventSystem)
		return false;
	INetworkMessageInternal *msg = g_networkMessages->FindNetworkMessagePartial(name);
	if (!msg)
		return false;
	CNetMessage *netmsg = msg->AllocateMessage();
	if (!netmsg)
		return false;
	auto *proto = static_cast<google::protobuf::MessageLite *>(const_cast<void *>(netmsg->AsProto()));
	if (!proto->ParsePartialFromArray(data, (int)len))
	{
		delete netmsg;
		return false;
	}
	g_gameEventSystem->PostEventAbstract(CSplitScreenSlot(-1), false, ABSOLUTE_PLAYER_LIMIT, reinterpret_cast<const uint64 *>(&recipients), msg, netmsg, 0,
										 BUF_RELIABLE);
	delete netmsg;
	return true;
}

// ---- Spawning with keyvalues ----------------------------------------------

bool shim_dispatch_spawn_kv(void *spawn_fn, void *entity, const char *const *keys, const char *const *values, int count)
{
	if (!spawn_fn || !entity)
		return false;
	CEntityKeyValues *kv = new CEntityKeyValues();
	kv->AddRef();
	for (int i = 0; i < count; i++)
		kv->SetString(keys[i], values[i]);
	reinterpret_cast<void (*)(void *, CEntityKeyValues *)>(spawn_fn)(entity, kv);
	kv->Release();
	return true;
}

// ---- custom_hud_layout ------------------------------------------------------
// Per-player / global Panorama state of a CCSCustomHudLayout, edited the way the game's own
// cs_script API does: panel ids, class names and dialog-variable names are interned in the
// entity's string tables, and each state holds (panel, class, status) and (panel, var, value).

struct CsHudDialogVar
{
	void *vtable;
	uint16 panel;
	uint16 var;
	CUtlString value;
	bool isSet;
};

struct CsHudHasClass
{
	uint16 panel;
	uint16 cls;
	int status; // -1 undefined (defer to global/layout), 0 removed, 1 added
};

static void **g_hudDialogVarVtable = nullptr;
void shim_set_hud_vtable(void **vtable) { g_hudDialogVarVtable = vtable; }

struct CsHudLayoutInfo
{
	bool ok = false;
	int32_t panelIds, classNames, varNames, playerStates, globalState;
	int32_t stCapture, stClasses, stVars;
	SchemaCollectionManipulatorFn_t statesManip = nullptr;
};

static SchemaCollectionManipulatorFn_t FindCollectionManipulator(CSchemaClassInfo *info, const char *field)
{
	for (int i = 0; info && i < info->m_nFieldCount; i++)
	{
		const SchemaClassFieldData_t &f = info->m_pFields[i];
		if (!f.m_pszName || strcmp(f.m_pszName, field) != 0 || !f.m_pType)
			continue;
		if (f.m_pType->m_eTypeCategory == SCHEMA_TYPE_ATOMIC && f.m_pType->m_eAtomicCategory == SCHEMA_ATOMIC_COLLECTION_OF_T)
			return static_cast<CSchemaType_Atomic_CollectionOfT *>(f.m_pType)->m_pfnManipulator;
	}
	return nullptr;
}

static const CsHudLayoutInfo &HudInfo()
{
	static CsHudLayoutInfo info;
	if (info.ok)
		return info;
	CsHudLayoutInfo n;
	CSchemaClassInfo *layout = FindClass("CCSCustomHudLayout");
	int varSize = shim_schema_class_size("HUDPanelDialogVariableString_t");
	int clsSize = shim_schema_class_size("HUDPanelHasClass_t");
	if (!layout || (varSize > 0 && varSize != (int)sizeof(CsHudDialogVar)) || (clsSize > 0 && clsSize != (int)sizeof(CsHudHasClass)))
		return info;
	n.statesManip = FindCollectionManipulator(layout, "m_vecPlayerLayoutStates");
	n.ok = n.statesManip && shim_schema_field("CCSCustomHudLayout", "m_vecPanelIds", &n.panelIds) &&
		   shim_schema_field("CCSCustomHudLayout", "m_vecClassNames", &n.classNames) &&
		   shim_schema_field("CCSCustomHudLayout", "m_vecDialogVariableNames", &n.varNames) &&
		   shim_schema_field("CCSCustomHudLayout", "m_vecPlayerLayoutStates", &n.playerStates) &&
		   shim_schema_field("CCSCustomHudLayout", "m_globalLayoutState", &n.globalState) &&
		   shim_schema_field("CCSCustomHudLayoutState", "m_bInputCaptureEnabled", &n.stCapture) &&
		   shim_schema_field("CCSCustomHudLayoutState", "m_vecHasClasses", &n.stClasses) &&
		   shim_schema_field("CCSCustomHudLayoutState", "m_vecDialogVariableStrings", &n.stVars);
	if (n.ok)
		info = n;
	return info;
}


// slot < 0 = the global (all players) state.
static char *HudState(void *layout, int slot)
{
	const CsHudLayoutInfo &o = HudInfo();
	if (!o.ok || !layout)
		return nullptr;
	if (slot < 0)
		return static_cast<char *>(layout) + o.globalState;
	void *vec = static_cast<char *>(layout) + o.playerStates;
	intptr_t count = reinterpret_cast<intptr_t>(o.statesManip(SCHEMA_COLLECTION_MANIPULATOR_ACTION_GET_COUNT, vec, 0, 0));
	if (count <= 0 || count > 256 || slot >= count)
		return nullptr;
	return static_cast<char *>(o.statesManip(SCHEMA_COLLECTION_MANIPULATOR_ACTION_GET_ELEMENT, vec, slot, 0));
}

static int HudIntern(void *layout, int32_t offset, const char *s)
{
	auto *v = reinterpret_cast<CUtlVector<CUtlString> *>(static_cast<char *>(layout) + offset);
	for (int i = 0; i < v->Count(); i++)
		if (strcmp(v->Element(i).Get(), s) == 0)
			return i;
	if (v->Count() >= 0xFFFF)
		return -1;
	return v->AddToTail(CUtlString(s));
}

// Names interned on the layout entity (the game client keeps 1024 of each). -1 if unknown.
int shim_hud_count(void *layout, int which)
{
	const CsHudLayoutInfo &o = HudInfo();
	if (!o.ok || !layout || which < CSRS_HUD_COUNT_PANELS || which > CSRS_HUD_COUNT_VARS)
		return -1;
	int32_t off = which == CSRS_HUD_COUNT_PANELS ? o.panelIds : which == CSRS_HUD_COUNT_CLASSES ? o.classNames : o.varNames;
	return reinterpret_cast<CUtlVector<CUtlString> *>(static_cast<char *>(layout) + off)->Count();
}

// The shim edits the layout's names and states in place, which the network
// layer doesn't see by itself: tell the engine every field it writes changed.
void shim_hud_mark_changed(void *layout, int vfunc_index)
{
	const CsHudLayoutInfo &o = HudInfo();
	if (!o.ok || !layout)
		return;
	const int32_t fields[] = {o.panelIds, o.classNames, o.varNames, o.playerStates, o.globalState};
	for (int32_t off : fields)
		shim_state_changed(layout, off, vfunc_index);
}

bool shim_hud_set_class(void *layout, int slot, const char *panel, const char *cls, int status)
{
	char *st = HudState(layout, slot);
	if (!st || !panel || !cls)
		return false;
	const CsHudLayoutInfo &o = HudInfo();
	int p = HudIntern(layout, o.panelIds, panel), c = HudIntern(layout, o.classNames, cls);
	if (p < 0 || c < 0)
		return false;
	auto *v = reinterpret_cast<CUtlVector<CsHudHasClass> *>(st + o.stClasses);
	for (int i = 0; i < v->Count(); i++)
	{
		CsHudHasClass &e = v->Element(i);
		if (e.panel == p && e.cls == c)
		{
			e.status = status;
			return true;
		}
	}
	CsHudHasClass e{(uint16)p, (uint16)c, status};
	v->AddToTail(e);
	return true;
}

bool shim_hud_set_text(void *layout, int slot, const char *panel, const char *var, const char *value, bool set)
{
	char *st = HudState(layout, slot);
	if (!st || !panel || !var || !g_hudDialogVarVtable)
		return false;
	const CsHudLayoutInfo &o = HudInfo();
	int p = HudIntern(layout, o.panelIds, panel), d = HudIntern(layout, o.varNames, var);
	if (p < 0 || d < 0)
		return false;
	auto *v = reinterpret_cast<CUtlVector<CsHudDialogVar> *>(st + o.stVars);
	for (int i = 0; i < v->Count(); i++)
	{
		CsHudDialogVar &e = v->Element(i);
		if (e.panel == p && e.var == d)
		{
			e.value = value ? value : "";
			e.isSet = set;
			return true;
		}
	}
	CsHudDialogVar e;
	e.vtable = g_hudDialogVarVtable;
	e.panel = (uint16)p;
	e.var = (uint16)d;
	e.value = value ? value : "";
	e.isSet = set;
	v->AddToTail(e);
	return true;
}

// Returns -1 when the slot has no state (nobody in it).
int shim_hud_capture(void *layout, int slot, int set)
{
	char *st = HudState(layout, slot);
	if (!st || slot < 0)
		return -1;
	bool *b = reinterpret_cast<bool *>(st + HudInfo().stCapture);
	if (set >= 0)
		*b = set != 0;
	return *b ? 1 : 0;
}

bool shim_hud_reset(void *layout, int slot)
{
	char *st = HudState(layout, slot);
	if (!st)
		return false;
	const CsHudLayoutInfo &o = HudInfo();
	reinterpret_cast<CUtlVector<CsHudHasClass> *>(st + o.stClasses)->RemoveAll();
	reinterpret_cast<CUtlVector<CsHudDialogVar> *>(st + o.stVars)->RemoveAll();
	if (slot >= 0)
		*reinterpret_cast<bool *>(st + o.stCapture) = false;
	return true;
}

} // extern "C"
