// Updating the app in place. As an NSP: the new version's contents go into the system's storage
// beside the old ones, and only then does the title's entry change from the old to the new. The
// entry's key stays the same, so the HOME Menu's own records need no change. As an NRO: the file is
// swapped when the app closes.
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <switch.h>
#include <unistd.h>

#include "ps5nx.h"

#define OLD_LIST "/switch/ps5upload/old-contents"
#define MOST 16

bool ps5nx_is_nsp(void) { return envIsNso(); }

// ---- NSP

typedef struct {
    u32 magic, storage, count;
    NcmContentId id[MOST];
} OldList;

typedef struct {
    NcmStorageId where;
    NcmContentMetaKey key;
    NcmContentMetaDatabase db;
    NcmContentStorage cs;
} Title;

static void title_close(Title *t) {
    ncmContentStorageClose(&t->cs);
    ncmContentMetaDatabaseClose(&t->db);
}

// This program's own entry in one of the storages.
static Result title_open(Title *t, NcmStorageId where) {
    u64 id = 0;
    Result rc = svcGetInfo(&id, InfoType_ProgramId, CUR_PROCESS_HANDLE, 0);
    if (R_FAILED(rc)) return rc;
    memset(t, 0, sizeof *t);
    t->where = where;
    rc = ncmOpenContentMetaDatabase(&t->db, where);
    if (R_FAILED(rc)) return rc;
    s32 total = 0, n = 0;
    NcmContentMetaKey key[2];
    rc = ncmContentMetaDatabaseList(&t->db, &total, &n, key, 2, NcmContentMetaType_Application, id, id, id, NcmContentInstallType_Full);
    if (R_SUCCEEDED(rc) && (total != 1 || n != 1 || key[0].id != id)) rc = MAKERESULT(Module_Libnx, LibnxError_NotFound);
    if (R_SUCCEEDED(rc)) rc = ncmOpenContentStorage(&t->cs, where);
    if (R_FAILED(rc)) {
        ncmContentMetaDatabaseClose(&t->db);
        return rc;
    }
    t->key = key[0];
    return 0;
}

// The title's entry: a head, more head, then what it consists of. NULL when it is not as expected.
static u8 *entry(Title *t, u64 *size) {
    u64 got = 0;
    if (R_FAILED(ncmContentMetaDatabaseGetSize(&t->db, size, &t->key)) || *size < sizeof(NcmContentMetaHeader) || *size > 0x4000) return NULL;
    u8 *v = malloc(*size);
    if (!v) return NULL;
    if (R_FAILED(ncmContentMetaDatabaseGet(&t->db, &t->key, &got, v, *size)) || got != *size) goto bad;
    const NcmContentMetaHeader *h = (const void *)v;
    if (sizeof *h + h->extended_header_size + h->content_count * sizeof(NcmContentInfo) > *size) goto bad;
    return v;
bad:
    free(v);
    return NULL;
}

static bool uses(const u8 *v, const NcmContentId *id) {
    const NcmContentMetaHeader *h = (const void *)v;
    const u8 *p = v + sizeof *h + h->extended_header_size;
    for (u32 i = 0; i < h->content_count; i++)
        if (!memcmp(p + i * sizeof(NcmContentInfo), id, sizeof *id)) return true;
    return false;
}

static Result copy_in(Title *t, FILE *f, const ps5nx_part_t *p, u8 *buf, size_t cap) {
    NcmContentId id;
    NcmPlaceHolderId ph;
    memcpy(&id, p->id, sizeof id);
    Result rc = ncmContentStorageGeneratePlaceHolderId(&t->cs, &ph);
    if (R_FAILED(rc)) return rc;
    rc = ncmContentStorageCreatePlaceHolder(&t->cs, &id, &ph, (s64)p->size);
    if (R_FAILED(rc)) return rc;
    if (fseeko(f, (off_t)p->at, SEEK_SET)) rc = MAKERESULT(Module_Libnx, LibnxError_IoError);
    for (u64 at = 0; R_SUCCEEDED(rc) && at < p->size;) {
        size_t n = p->size - at < cap ? p->size - at : cap;
        if (fread(buf, 1, n, f) != n) rc = MAKERESULT(Module_Libnx, LibnxError_IoError);
        else rc = ncmContentStorageWritePlaceHolder(&t->cs, &ph, at, buf, n);
        at += n;
    }
    if (R_SUCCEEDED(rc)) rc = ncmContentStorageRegister(&t->cs, &id, &ph);
    if (R_FAILED(rc)) ncmContentStorageDeletePlaceHolder(&t->cs, &ph);
    return rc;
}

// The new version's own list of its contents, from inside its .cnmt.nca.
static Result read_cnmt(Title *t, const NcmContentId *id, u8 *buf, size_t cap, u64 *size) {
    char path[FS_MAX_PATH] = {0};
    FsFileSystem fs;
    FsDir dir;
    FsFile file;
    static FsDirectoryEntry e;
    s64 n = 0;
    Result rc = ncmContentStorageGetPath(&t->cs, path, sizeof path, id);
    if (R_FAILED(rc)) return rc;
    rc = fsOpenFileSystemWithId(&fs, 0, FsFileSystemType_ContentMeta, path, FsContentAttributes_All);
    if (R_FAILED(rc)) return rc;
    rc = fsFsOpenDirectory(&fs, "/", FsDirOpenMode_ReadFiles, &dir);
    if (R_SUCCEEDED(rc)) {
        rc = fsDirRead(&dir, &n, 1, &e);
        fsDirClose(&dir);
    }
    if (R_SUCCEEDED(rc) && n != 1) rc = MAKERESULT(Module_Libnx, LibnxError_NotFound);
    if (R_SUCCEEDED(rc)) {
        char name[FS_MAX_PATH];
        snprintf(name, sizeof name, "/%.700s", e.name);
        rc = fsFsOpenFile(&fs, name, FsOpenMode_Read, &file);
        if (R_SUCCEEDED(rc)) {
            rc = fsFileRead(&file, 0, buf, cap, FsReadOption_None, size);
            fsFileClose(&file);
        }
    }
    fsFsClose(&fs);
    return rc;
}

typedef struct {
    u64 id;
    u32 version;
    u8 type, platform;
    u16 extended_header_size, content_count, content_meta_count;
    u8 attributes, storage_id, install_type, committed;
    u32 required_download_system_version, reserved;
} PackagedHeader;
_Static_assert(sizeof(PackagedHeader) == 0x20 && sizeof(NcmPackagedContentInfo) == 0x38 && sizeof(NcmContentInfo) == 0x18, "layout");

// The entry for the new version, or NULL when its list does not fit this title or these files.
static u8 *new_entry(const Title *t, const u8 *cnmt, u64 len, const ps5nx_part_t *parts, size_t n, u64 *size) {
    const PackagedHeader *p = (const void *)cnmt;
    if (len < sizeof *p || p->id != t->key.id || p->version != t->key.version || p->type != t->key.type) return NULL;
    if (p->content_meta_count || p->content_count + 1u != n || p->extended_header_size != sizeof(NcmApplicationMetaExtendedHeader)) return NULL;
    if (sizeof *p + p->extended_header_size + p->content_count * sizeof(NcmPackagedContentInfo) > len) return NULL;
    *size = sizeof(NcmContentMetaHeader) + p->extended_header_size + n * sizeof(NcmContentInfo);
    u8 *v = calloc(1, *size);
    if (!v) return NULL;
    NcmContentMetaHeader h = {p->extended_header_size, (u16)n, 0, p->attributes, 0};
    memcpy(v, &h, sizeof h);
    memcpy(v + sizeof h, cnmt + sizeof *p, p->extended_header_size);
    NcmContentInfo *out = (NcmContentInfo *)(v + sizeof h + p->extended_header_size);
    for (size_t i = 0; i < n; i++) {
        if (!parts[i].meta) continue;
        memcpy(&out->content_id, parts[i].id, 16);
        ncmU64ToContentInfoSize(parts[i].size, out);
        out->content_type = NcmContentType_Meta;
        out++;
    }
    const NcmPackagedContentInfo *c = (const void *)(cnmt + sizeof *p + p->extended_header_size);
    bool program = false;
    for (u32 i = 0; i < p->content_count; i++, out++) {
        u64 want;
        bool here = false;
        ncmContentInfoSizeToU64(&c[i].info, &want);
        for (size_t k = 0; k < n; k++) here |= !parts[k].meta && parts[k].size == want && !memcmp(parts[k].id, &c[i].info.content_id, 16);
        if (!here) {
            free(v);
            return NULL;
        }
        program |= c[i].info.content_type == NcmContentType_Program;
        *out = c[i].info;
    }
    if (!program) {
        free(v);
        return NULL;
    }
    return v;
}

static bool set_entry(Title *t, const u8 *v, u64 size, Result *rc) {
    *rc = ncmContentMetaDatabaseSet(&t->db, &t->key, v, size);
    if (R_SUCCEEDED(*rc)) *rc = ncmContentMetaDatabaseCommit(&t->db);
    if (R_FAILED(*rc)) return false;
    u64 got = 0;
    u8 *now = entry(t, &got);
    bool same = now && got == size && !memcmp(now, v, size);
    free(now);
    return same;
}

int ps5nx_install_nsp(const char *path, const ps5nx_part_t *parts, size_t n, char *why, size_t cap) {
    enum { BUF = 0x100000 };
    Title t, other;
    Result rc;
    bool added[MOST] = {0}, ok = false;
    const char *step = "";
    u8 *buf = NULL, *old = NULL, *new = NULL;
    u64 old_size = 0, new_size = 0, len = 0;
    FILE *f = NULL;
    if (n > MOST) return -1;
    rc = ncmInitialize();
    if (R_FAILED(rc)) {
        snprintf(why, cap, "The Switch did not allow installing (%04u-%04u).", 2000 + R_MODULE(rc), R_DESCRIPTION(rc));
        return -1;
    }
    bool sd = R_SUCCEEDED(rc = title_open(&t, NcmStorageId_SdCard));
    if (!sd) rc = title_open(&t, NcmStorageId_BuiltInUser);
    if (R_FAILED(rc)) {
        snprintf(why, cap, "PS5Upload's own entry was not found (%04u-%04u). Install the new version with DBI.", 2000 + R_MODULE(rc), R_DESCRIPTION(rc));
        ncmExit();
        return -1;
    }
    if (sd && R_SUCCEEDED(title_open(&other, NcmStorageId_BuiltInUser))) {
        // Which of the two is running is not to be guessed.
        title_close(&other);
        title_close(&t);
        ncmExit();
        snprintf(why, cap, "PS5Upload is installed twice, on the SD card and in the Switch. Delete it and install the new version with DBI.");
        return -1;
    }

    step = "reading the installed version";
    old = entry(&t, &old_size);
    buf = malloc(BUF);
    f = fopen(path, "rb");
    if (!old || !buf || !f) goto end;

    step = "copying";
    const NcmContentId *meta = NULL;
    for (size_t i = 0; i < n; i++) {
        NcmContentId id;
        bool has = false;
        memcpy(&id, parts[i].id, sizeof id);
        if (parts[i].meta) meta = (const NcmContentId *)parts[i].id;
        rc = ncmContentStorageHas(&t.cs, &has, &id);
        if (R_SUCCEEDED(rc) && !has) {
            rc = copy_in(&t, f, &parts[i], buf, BUF);
            added[i] = R_SUCCEEDED(rc);
        }
        if (R_FAILED(rc)) goto end;
    }

    step = "reading the new version";
    if (!meta) goto end;
    rc = read_cnmt(&t, meta, buf, BUF, &len);
    if (R_FAILED(rc)) goto end;
    step = "checking the new version";
    new = new_entry(&t, buf, len, parts, n, &new_size);
    if (!new) goto end;

    // Written down first: what is left over is thrown away at the next start.
    const NcmContentMetaHeader *h = (const void *)old;
    OldList l = {0x4f4e5850, t.where, 0, {{{0}}}};
    for (u32 i = 0; i < h->content_count && l.count < MOST; i++) {
        NcmContentId id;
        memcpy(&id, old + sizeof *h + h->extended_header_size + i * sizeof(NcmContentInfo), sizeof id);
        if (!uses(new, &id)) l.id[l.count++] = id;
    }
    FILE *o = fopen(OLD_LIST, "wb");
    if (o) {
        fwrite(&l, sizeof l, 1, o);
        fclose(o);
    }
    step = "changing to the new version";
    ok = set_entry(&t, new, new_size, &rc);
    if (!ok) {
        Result back;
        bool restored = set_entry(&t, old, old_size, &back);
        ps5nx_log(restored ? "update: the old entry is back" : "update: the old entry could NOT be put back");
        if (!restored) {
            // Keep everything: one of the two is what the entry names.
            memset(added, 0, sizeof added);
            step = "changing to the new version. Install PS5Upload again with DBI";
        }
    }

end:
    if (!ok) {
        for (size_t i = 0; i < n; i++) {
            NcmContentId id;
            memcpy(&id, parts[i].id, sizeof id);
            if (added[i]) ncmContentStorageDelete(&t.cs, &id);
        }
        remove(OLD_LIST);
        snprintf(why, cap, "The Switch refused the new version while %s (%04u-%04u).", step, R_FAILED(rc) ? 2000 + R_MODULE(rc) : 0, R_FAILED(rc) ? R_DESCRIPTION(rc) : 0);
    }
    if (f) fclose(f);
    free(buf);
    free(old);
    free(new);
    title_close(&t);
    ncmExit();
    return ok ? 0 : -1;
}

// At the start of a new version: the contents only the one before it used.
void ps5nx_install_tidy(void) {
    OldList l;
    Title t;
    if (!envIsNso()) return;
    FILE *f = fopen(OLD_LIST, "rb");
    if (!f) return;
    bool whole = fread(&l, sizeof l, 1, f) == 1 && l.magic == 0x4f4e5850 && l.count <= MOST;
    fclose(f);
    if (whole && R_SUCCEEDED(ncmInitialize())) {
        if (R_SUCCEEDED(title_open(&t, (NcmStorageId)l.storage))) {
            u64 size;
            u8 *now = entry(&t, &size);
            for (u32 i = 0; now && i < l.count; i++)
                if (!uses(now, &l.id[i])) ncmContentStorageDelete(&t.cs, &l.id[i]);
            free(now);
            title_close(&t);
        }
        ncmExit();
        ps5nx_log("update: the old version is cleared away");
    }
    remove(OLD_LIST);
}

// ---- NRO

static char g_self[FS_MAX_PATH], g_new[FS_MAX_PATH];

void ps5nx_self(const char *path) {
    if (path && !envIsNso() && strlen(path) > 4 && !strcasecmp(path + strlen(path) - 4, ".nro") && access(path, R_OK) == 0)
        snprintf(g_self, sizeof g_self, "%s", path);
}

int ps5nx_replace_nro(const char *path) {
    if (!g_self[0]) return -1;
    snprintf(g_new, sizeof g_new, "%s", path);
    return 0;
}

// Last of all, when nothing in the old file is open any more.
void ps5nx_replace_now(void) {
    char old[FS_MAX_PATH + 8], arg[FS_MAX_PATH + 8];
    if (!g_new[0]) return;
    snprintf(old, sizeof old, "%s.old", g_self);
    remove(old);
    if (rename(g_self, old)) {
        ps5nx_log("update: the app's file could not be moved away");
        return;
    }
    if (rename(g_new, g_self)) {
        ps5nx_log(rename(old, g_self) ? "update: the app's file is now called .nro.old" : "update: the new file could not be moved into place");
        return;
    }
    remove(old);
    ps5nx_log("update: the app's file is replaced");
    snprintf(arg, sizeof arg, "\"%s\"", g_self);
    if (envHasNextLoad()) envSetNextLoad(g_self, arg);
}
