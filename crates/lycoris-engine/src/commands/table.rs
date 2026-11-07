/// Which subsystem a command belongs to. Used to route a decoded command to a
/// typed request; it is a routing decision of this port, taken from the opcode
/// ranges the legacy dispatch table and `event-playback-audit.md` group by, and
/// is not itself engine evidence.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum CommandFamily {
    Script,
    Inventory,
    Equipment,
    Actor,
    Background,
    Camera,
    Fade,
    Effect,
    Movie,
    Audio,
    Vibration,
    Message,
    Person,
    Battle,
    CharaPut,
}

impl CommandFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Inventory => "inventory",
            Self::Equipment => "equipment",
            Self::Actor => "actor",
            Self::Background => "background",
            Self::Camera => "camera",
            Self::Fade => "fade",
            Self::Effect => "effect",
            Self::Movie => "movie",
            Self::Audio => "audio",
            Self::Vibration => "vibration",
            Self::Message => "message",
            Self::Person => "person",
            Self::Battle => "battle",
            Self::CharaPut => "charaput",
        }
    }
}

/// Where an opcode enters this port. This is routing metadata, not a verdict
/// about native behavior of any form or its downstream consumers.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum CommandRoute {
    /// The interpreter has a dedicated dispatch arm.
    ExplicitInterpreter,
    /// Generic request path with an owner declared by World::executes.
    GenericWorldOwner,
    /// Generic request path without a declared World::executes owner.
    /// This category does not prove that every form lacks a consumer.
    GenericUnowned,
    /// Named native handler whose body is an intentional no-op.
    NativeNoOp,
    /// No named native handler; the shared native default is a no-op.
    NativeDefaultNoOp,
}

/// One opcode's row.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommandInfo {
    pub opcode: u8,
    /// `evd_tool` regression label. Not an engine symbol.
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub name: crate::snapshot::StaticName,

    pub family: CommandFamily,
    pub route: CommandRoute,
}

/// The shared default handler every unnamed opcode dispatches to.
///
/// USA 0x2C55D0 takes no operand and returns -1 (`jr ra; li v0,-1`).
/// StepProcess (0x2C5A20) advances by the header count for any return <= 0,
/// so an unnamed opcode is a silent advance in the engine. The route is
/// NativeDefaultNoOp; execution policy and diagnostics are chosen by the
/// interpreter.
const ROWS: &[CommandInfo] = &[
    CommandInfo {
        opcode: 0x00,
        name: "end_script",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x01,
        name: "script_start_with_stack_data",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x02,
        name: "conditional_relative_jump",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x03,
        name: "various_trigger",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x04,
        name: "script_start_or_inline_call",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x05,
        name: "conditional_end_script",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x06,
        name: "load_script_file",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x0a,
        name: "change_game_mode_and_flags",
        family: CommandFamily::Script,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x0b,
        name: "script_stop",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x0d,
        name: "marker_seek",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x0e,
        name: "script_callback_notify",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x0f,
        name: "nop_0f",
        family: CommandFamily::Script,
        route: CommandRoute::NativeNoOp,
    },
    CommandInfo {
        opcode: 0x10,
        name: "set_config_event_flags",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x11,
        name: "scene_save_env_push_pop",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x12,
        name: "time_schedule_event_value_control",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x13,
        name: "lycoris_time_enable_control",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x14,
        name: "eval_int_expression",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x15,
        name: "set_script_defaults",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x16,
        name: "battle_result_drop_setup",
        family: CommandFamily::Script,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x17,
        name: "battle_result_character_entry",
        family: CommandFamily::Script,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x18,
        name: "party_membership_control",
        family: CommandFamily::Script,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x19,
        name: "personal_item_inventory",
        family: CommandFamily::Inventory,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x1a,
        name: "character_equipment_control",
        family: CommandFamily::Equipment,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x1b,
        name: "window_message_dispatch",
        family: CommandFamily::Message,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x1c,
        name: "stand_position_to_current_context",
        family: CommandFamily::Script,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x1d,
        name: "set_global_float_266c",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x1e,
        name: "packing_file_load_or_release",
        family: CommandFamily::Script,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x1f,
        name: "set_pause_float",
        family: CommandFamily::Script,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x20,
        name: "character_data_load_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x21,
        name: "character_delete_or_detach_data",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x22,
        name: "character_attach_render_setup",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x23,
        name: "character_animation_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x24,
        name: "character_virtual_command_24",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x25,
        name: "character_sub_animation_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x26,
        name: "character_or_background_attach_parent",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x27,
        name: "character_or_background_detach_parent",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x28,
        name: "character_move_point_buffer",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x29,
        name: "character_move_pause",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x2a,
        name: "character_movement_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x2b,
        name: "character_precreate_animation_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x2c,
        name: "character_persistence_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x2d,
        name: "character_rotate_or_option_target",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x2e,
        name: "nop_2e",
        family: CommandFamily::Actor,
        route: CommandRoute::NativeNoOp,
    },
    CommandInfo {
        opcode: 0x2f,
        name: "character_attribute_or_collision",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x30,
        name: "character_move_position",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x31,
        name: "character_collision_setup",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x32,
        name: "character_auto_rate_visual_animation",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x33,
        name: "character_eye_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x34,
        name: "character_expression_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x35,
        name: "character_single_manager_command",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x36,
        name: "character_animation_signal_query",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x37,
        name: "character_effect_tail_or_mosaic",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x38,
        name: "character_particle_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x39,
        name: "character_event_leave_manager",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x3a,
        name: "character_capture_setup",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x3b,
        name: "strong_motion_blend_for_dynamics",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x40,
        name: "background_load_data",
        family: CommandFamily::Background,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x41,
        name: "person_all_check_map_inout",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x42,
        name: "background_setting_map",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x43,
        name: "background_delete_data",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x44,
        name: "background_change_map_with_drop_sort",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x45,
        name: "background_play_animation",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x46,
        name: "background_stop_animation",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x47,
        name: "background_display_visibility",
        family: CommandFamily::Background,

        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x48,
        name: "landscape_group_visibility",
        family: CommandFamily::Background,

        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x49,
        name: "landscape_set_position",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x4a,
        name: "position_vibration_param",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x4b,
        name: "background_animation_speed",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x4c,
        name: "background_runtime_field_update",
        family: CommandFamily::Background,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x4d,
        name: "background_auto_rate_animation",
        family: CommandFamily::Background,
        // The colour-rate element is executed
        // (`World::background_auto_rate`); the other four are reported by
        // name. See `lycoris_engine::background::command_4d`.
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x4e,
        name: "background_animation_query_to_event_value",
        family: CommandFamily::Background,
        // Native inline-name assignment selectors13/frame and14/section are
        // executed; other query/arithmetic modes report their boundary.
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x4f,
        name: "map_object_disp_control",
        family: CommandFamily::Background,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x50,
        name: "camera_select_or_target",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x51,
        name: "camera_system_mode_control",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x52,
        name: "camera_transform_param_control",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x53,
        name: "camera_animation_play",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x54,
        name: "camera_move_etc",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x55,
        name: "camera_capture_target_control",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x56,
        name: "camera_move_etc_from_existing_info",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x57,
        name: "position_vibration_vector",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x58,
        name: "position_vibration_clear",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x59,
        name: "camera_or_color_animation",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x5a,
        name: "camera_flag_toggles",
        family: CommandFamily::Camera,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x60,
        name: "load_texture_file",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x61,
        name: "load_paf_file",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x62,
        name: "sprite_config_bitfield",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x63,
        name: "primitive_animation_slot_control",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x64,
        name: "primitive_play_paf_sequence",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x65,
        name: "primitive_stop_paf_sequence",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x66,
        name: "primitive_set_priority",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x67,
        name: "fade_control",
        family: CommandFamily::Fade,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x68,
        name: "global_object_visual_state",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x69,
        name: "primitive_helper_byte_control",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x6a,
        name: "primitive_move_sprtg",
        family: CommandFamily::Effect,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x70,
        name: "set_bgm",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x71,
        name: "play_bgm",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x72,
        name: "stop_or_pause_bgm",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x73,
        name: "set_bgm_volume",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x74,
        name: "load_sound_file_or_voice",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x75,
        name: "play_sound_effect",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x76,
        name: "stop_sound_effect",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x78,
        name: "sound_field_e0_set",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x79,
        name: "sound_listener_point",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x7a,
        name: "sound_effect_stack",
        family: CommandFamily::Audio,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x7c,
        name: "play_movie",
        family: CommandFamily::Movie,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x7d,
        name: "stop_movie",
        family: CommandFamily::Movie,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x80,
        name: "load_vibration_data",
        family: CommandFamily::Vibration,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x81,
        name: "vibration_sequence_play",
        family: CommandFamily::Vibration,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x82,
        name: "stop_vibration_sequence",
        family: CommandFamily::Vibration,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x83,
        name: "play_vibration",
        family: CommandFamily::Vibration,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0x88,
        name: "talk_load_data",
        family: CommandFamily::Message,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x89,
        name: "talk_rmf_start",
        family: CommandFamily::Message,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x8a,
        name: "window_message_mode_control",
        family: CommandFamily::Message,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0x8b,
        name: "talk_bustup_display",
        family: CommandFamily::Message,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x8e,
        name: "text_message_layout",
        family: CommandFamily::Message,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0x8f,
        name: "text_message_output",
        family: CommandFamily::Message,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0xa0,
        name: "battle_character_fall_or_plugin_control",
        family: CommandFamily::Actor,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xa1,
        name: "nop_a1",
        family: CommandFamily::Actor,
        route: CommandRoute::NativeNoOp,
    },
    CommandInfo {
        opcode: 0xc0,
        name: "character_person_schedule_list",
        family: CommandFamily::Person,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xc1,
        name: "map_change_or_map_inout_check",
        family: CommandFamily::Person,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xc2,
        name: "nop_c2",
        family: CommandFamily::Person,
        route: CommandRoute::NativeNoOp,
    },
    CommandInfo {
        opcode: 0xc3,
        name: "person_allow_attribute",
        family: CommandFamily::Person,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xc4,
        name: "character_person_field_update",
        family: CommandFamily::Person,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xc5,
        name: "set_lycoris_time",
        family: CommandFamily::Person,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0xc6,
        name: "person_field_control_c6",
        family: CommandFamily::Person,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xc7,
        name: "person_include_character",
        family: CommandFamily::Person,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xd0,
        name: "battle_character_make_or_delete",
        family: CommandFamily::Battle,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0xd1,
        name: "character_collision_control_d1",
        family: CommandFamily::Battle,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0xd2,
        name: "character_script_param_holder",
        family: CommandFamily::Battle,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0xd3,
        name: "battle_copy_character",
        family: CommandFamily::Battle,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0xd4,
        name: "battle_volty_distance",
        family: CommandFamily::Battle,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0xd5,
        name: "special_effect_execute_or_abort",
        family: CommandFamily::Battle,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xd6,
        name: "battle_character_send_message",
        family: CommandFamily::Battle,
        route: CommandRoute::GenericUnowned,
    },
    CommandInfo {
        opcode: 0xe0,
        name: "chara_put_attach_life_flag",
        family: CommandFamily::CharaPut,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xe1,
        name: "chara_put_query_flag_numbers",
        family: CommandFamily::CharaPut,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xe2,
        name: "chara_put_set_live_flags",
        family: CommandFamily::CharaPut,
        route: CommandRoute::GenericWorldOwner,
    },
    CommandInfo {
        opcode: 0xf0,
        name: "special_schedule_percent_or_battle_person_command",
        family: CommandFamily::Script,
        route: CommandRoute::ExplicitInterpreter,
    },
    CommandInfo {
        opcode: 0xff,
        name: "nop_ff",
        family: CommandFamily::Script,
        route: CommandRoute::NativeNoOp,
    },
];

/// The row for `opcode`, or the `Unknown` row the engine's default handler
/// stands for.
pub fn info(opcode: u8) -> CommandInfo {
    match ROWS.binary_search_by_key(&opcode, |row| row.opcode) {
        Ok(index) => ROWS.get(index).copied().unwrap_or(unnamed(opcode)),
        Err(_) => unnamed(opcode),
    }
}

fn unnamed(opcode: u8) -> CommandInfo {
    CommandInfo {
        opcode,
        name: "unnamed",
        family: CommandFamily::Script,
        route: CommandRoute::NativeDefaultNoOp,
    }
}

/// Every named opcode, in opcode order.
pub fn rows() -> &'static [CommandInfo] {
    ROWS
}
