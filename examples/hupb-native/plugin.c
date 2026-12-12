#include "hupb_plugin.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define VOICES 16
#define TWO_PI 6.2831853071795864769f

typedef struct voice {
    float phase;
    float increment;
    float amplitude;
    uint8_t key;
    int active;
} voice;

typedef struct instance {
    uint32_t sample_rate;
    float gain;
    voice voices[VOICES];
} instance;

static void *plugin_create(uint32_t sample_rate, uint32_t max_block_size) {
    (void)max_block_size;
    instance *p = (instance *)calloc(1, sizeof(instance));
    if (!p) return NULL;
    p->sample_rate = sample_rate ? sample_rate : 48000;
    p->gain = 0.2f;
    return p;
}

static void plugin_destroy(void *opaque) { free(opaque); }

static int32_t plugin_activate(void *opaque, uint32_t sample_rate, uint32_t max_block_size) {
    (void)max_block_size;
    instance *p = (instance *)opaque;
    if (!p || sample_rate < 8000) return 0;
    p->sample_rate = sample_rate;
    return 1;
}

static void plugin_deactivate(void *opaque) { (void)opaque; }

static void note_on(instance *p, const hupb_note_event *event) {
    if (event->key > 127 || event->velocity == 0) return;
    voice *v = NULL;
    for (uint32_t i = 0; i < VOICES; ++i) {
        if (!p->voices[i].active) { v = &p->voices[i]; break; }
    }
    if (!v) v = &p->voices[0];
    const float hz = 440.0f * powf(2.0f, ((float)event->key - 69.0f) / 12.0f);
    v->phase = 0.0f;
    v->increment = TWO_PI * hz / (float)p->sample_rate;
    v->amplitude = (float)event->velocity / 127.0f;
    v->key = event->key;
    v->active = 1;
}

static int32_t plugin_process(void *opaque,
                              const float *input_left, const float *input_right,
                              float *output_left, float *output_right,
                              uint32_t frames, const hupb_note_event *events,
                              uint32_t event_count,
                              const hupb_parameter_event *parameter_events,
                              uint32_t parameter_event_count) {
    (void)input_left; (void)input_right;
    instance *p = (instance *)opaque;
    if (!p || !output_left || !output_right) return 0;
    uint32_t event_index = 0;
    uint32_t parameter_index = 0;
    for (uint32_t frame = 0; frame < frames; ++frame) {
        while (event_index < event_count && events[event_index].frame_offset == frame) {
            const hupb_note_event *e = &events[event_index++];
            if (e->type == 1) note_on(p, e);
            else {
                for (uint32_t i = 0; i < VOICES; ++i)
                    if (p->voices[i].active && p->voices[i].key == e->key)
                        p->voices[i].active = 0;
            }
        }
        while (parameter_index < parameter_event_count &&
               parameter_events[parameter_index].frame_offset == frame) {
            const hupb_parameter_event *event = &parameter_events[parameter_index++];
            if (event->id == 1 && isfinite(event->value))
                p->gain = fminf(1.0f, fmaxf(0.0f, event->value));
        }
        float sample = 0.0f;
        for (uint32_t i = 0; i < VOICES; ++i) {
            voice *v = &p->voices[i];
            if (!v->active) continue;
            sample += sinf(v->phase) * v->amplitude;
            v->phase += v->increment;
            if (v->phase >= TWO_PI) v->phase -= TWO_PI;
        }
        sample *= p->gain / (float)VOICES;
        output_left[frame] = sample;
        output_right[frame] = sample;
    }
    return 1;
}

static uint32_t plugin_parameter_count(void *opaque) { (void)opaque; return 1; }

static int32_t plugin_parameter_info(void *opaque, uint32_t index, hupb_parameter_info *out) {
    (void)opaque;
    if (index != 0 || !out || out->struct_size < sizeof(*out)) return 0;
    out->id = 1;
    out->name = "Output";
    out->unit = "";
    out->default_value = 0.2f;
    out->flags = 1;
    out->steps = 0;
    return 1;
}

static float plugin_parameter_get(void *opaque, uint32_t id) {
    instance *p = (instance *)opaque;
    return (p && id == 1) ? p->gain : 0.0f;
}

static int32_t plugin_parameter_set(void *opaque, uint32_t id, float value) {
    instance *p = (instance *)opaque;
    if (!p || id != 1 || !isfinite(value)) return 0;
    p->gain = fminf(1.0f, fmaxf(0.0f, value));
    return 1;
}

static uint32_t plugin_save_state(void *opaque, uint8_t *dst, uint32_t capacity) {
    instance *p = (instance *)opaque;
    if (!p) return 0;
    if (!dst) return (uint32_t)sizeof(float);
    if (capacity < sizeof(float)) return (uint32_t)sizeof(float);
    memcpy(dst, &p->gain, sizeof(float));
    return (uint32_t)sizeof(float);
}

static int32_t plugin_is_active(void *opaque) {
    instance *p = (instance *)opaque;
    if (!p) return 0;
    for (uint32_t i = 0; i < VOICES; ++i)
        if (p->voices[i].active) return 1;
    return 0;
}

static int32_t plugin_load_state(void *opaque, const uint8_t *src, uint32_t size) {
    instance *p = (instance *)opaque;
    if (!p || !src || size != sizeof(float)) return 0;
    float gain;
    memcpy(&gain, src, sizeof(float));
    if (!isfinite(gain) || gain < 0.0f || gain > 1.0f) return 0;
    p->gain = gain;
    return 1;
}

HUPB_EXPORT int32_t hupb_plugin_query(uint32_t host_abi,
                                      hupb_plugin_descriptor *descriptor,
                                      hupb_plugin_api *api) {
    if (host_abi != HUPB_ABI_VERSION || !descriptor || !api) return 0;
    if (descriptor->struct_size < sizeof(*descriptor) || api->struct_size < sizeof(*api)) return 0;

    descriptor->struct_size = (uint32_t)sizeof(*descriptor);
    api->struct_size = (uint32_t)sizeof(*api);
    descriptor->abi_version = HUPB_ABI_VERSION;
    descriptor->id = "org.hyperionelectronics.hupb.sine";
    descriptor->name = "HUPB Sine Instrument";
    descriptor->vendor = "Hyperion Electronics";
    descriptor->version = "0.1.0";
    descriptor->kind = HUPB_PLUGIN_INSTRUMENT;
    descriptor->input_channels = 0;
    descriptor->output_channels = 2;
    descriptor->flags = 0;

    api->abi_version = HUPB_ABI_VERSION;
    api->create = plugin_create;
    api->destroy = plugin_destroy;
    api->activate = plugin_activate;
    api->deactivate = plugin_deactivate;
    api->process = plugin_process;
    api->parameter_count = plugin_parameter_count;
    api->parameter_info = plugin_parameter_info;
    api->parameter_get = plugin_parameter_get;
    api->parameter_set = plugin_parameter_set;
    api->save_state = plugin_save_state;
    api->load_state = plugin_load_state;
    api->is_active = plugin_is_active;
    return 1;
}
