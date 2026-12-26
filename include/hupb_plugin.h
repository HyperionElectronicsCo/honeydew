/*
 * Honeydew Universal Plugin Bridge (HUPB) - Native Android Plugin ABI
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * This is a C ABI: plugins must be built for Android ARM64 (aarch64-linux-android).
 * Export exactly one discovery symbol: hupb_plugin_query.
 */
#ifndef HUPB_PLUGIN_H
#define HUPB_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

#if defined(__GNUC__)
#define HUPB_EXPORT __attribute__((visibility("default")))
#else
#define HUPB_EXPORT
#endif

#ifdef __cplusplus
extern "C" {
#endif

#define HUPB_ABI_VERSION 1u
#define HUPB_ENTRY_SYMBOL "hupb_plugin_query"

typedef enum hupb_plugin_kind {
    HUPB_PLUGIN_INSTRUMENT = 1,
    HUPB_PLUGIN_EFFECT = 2
} hupb_plugin_kind;

typedef struct hupb_audio_buffer {
    float *left;
    float *right;
    uint32_t frames;
} hupb_audio_buffer;

typedef struct hupb_note_event {
    uint32_t frame_offset;
    uint8_t key;
    uint8_t velocity; /* MIDI 0..127 */
    uint8_t channel;  /* MIDI 0..15 */
    uint8_t type;     /* 1 = note-on, 0 = note-off */
} hupb_note_event;

typedef struct hupb_parameter_event {
    uint32_t frame_offset;
    uint32_t id;
    float value; /* normalized 0..1 */
} hupb_parameter_event;

typedef struct hupb_parameter_info {
    uint32_t struct_size;
    uint32_t id;
    const char *name;       /* UTF-8, valid until plugin destroy */
    const char *unit;       /* UTF-8; may be NULL */
    float default_value;    /* normalized 0..1 */
    uint32_t flags;         /* bit 0 automatable, bit 1 read-only, bit 2 stepped */
    uint32_t steps;         /* 0 = continuous */
} hupb_parameter_info;

typedef struct hupb_plugin_descriptor {
    uint32_t struct_size;
    uint32_t abi_version;
    const char *id;         /* stable, unique within vendor */
    const char *name;       /* UTF-8 */
    const char *vendor;     /* UTF-8 */
    const char *version;    /* UTF-8 */
    uint32_t kind;          /* hupb_plugin_kind */
    uint32_t input_channels;
    uint32_t output_channels; /* HUPB v1 currently requires stereo output */
    uint32_t flags;         /* reserved; must be zero in v1 */
} hupb_plugin_descriptor;

typedef struct hupb_plugin_api {
    uint32_t struct_size;
    uint32_t abi_version;

    /* Instance lifecycle. create returns NULL on failure. */
    void *(*create)(uint32_t sample_rate, uint32_t max_block_size);
    void (*destroy)(void *instance);
    int32_t (*activate)(void *instance, uint32_t sample_rate, uint32_t max_block_size);
    void (*deactivate)(void *instance);

    /* Audio callback. Buffers are planar, non-interleaved stereo.
       Instruments receive note events; effects receive input and write output in place. */
    int32_t (*process)(void *instance,
                       const float *input_left,
                       const float *input_right,
                       float *output_left,
                       float *output_right,
                       uint32_t frames,
                       const hupb_note_event *events,
                       uint32_t event_count,
                       const hupb_parameter_event *parameter_events,
                       uint32_t parameter_event_count);

    /* Parameter values are normalized to 0..1. */
    uint32_t (*parameter_count)(void *instance);
    int32_t (*parameter_info)(void *instance, uint32_t index, hupb_parameter_info *out_info);
    float (*parameter_get)(void *instance, uint32_t id);
    int32_t (*parameter_set)(void *instance, uint32_t id, float value);

    /* Optional opaque state. save_state returns required bytes when dst is NULL.
       load_state returns non-zero on success. */
    uint32_t (*save_state)(void *instance, uint8_t *dst, uint32_t capacity);
    int32_t (*load_state)(void *instance, const uint8_t *src, uint32_t size);

    /* Optional: non-zero while an instrument has voices/tail to render. */
    int32_t (*is_active)(void *instance);
} hupb_plugin_api;

/* Return non-zero only when host_abi is supported. Fill descriptor and api completely.
   All pointers remain valid for the lifetime of the loaded shared library. */
typedef int32_t (*hupb_plugin_query_fn)(uint32_t host_abi,
                                        hupb_plugin_descriptor *out_descriptor,
                                        hupb_plugin_api *out_api);

HUPB_EXPORT int32_t hupb_plugin_query(uint32_t host_abi,
                                      hupb_plugin_descriptor *out_descriptor,
                                      hupb_plugin_api *out_api);

#ifdef __cplusplus
}
#endif
#endif /* HUPB_PLUGIN_H */
