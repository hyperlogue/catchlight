"use strict";

module.exports = class Catchlight {
  constructor(TB) {
    this.TB = TB;
    this.name = "Catchlight";
    this.plugin_text = "Animate .clm characters on Tyrano character layers.";
    this.plugin_img = "no_image";
  }

  triggerInstall() {}

  defineComponents() {
    const TB = this.TB;
    const components = {};
    function text(key, name, value = "", required = true) {
      return {
        type: "Text", name, default_val: value, validate: { required },
        onChange(val, component) { TB.component.changeParam(component, key, val); },
      };
    }
    function add(tag, name, help, params) {
      components[tag] = {
        info: { default: true, name, help, icon: "s-icon-star-full" },
        component: {
          name, component_type: "Simple",
          default_view: { icon: "s-icon-star-full", icon_color: "#FFFF99", category: "plugin" },
          param_view: {},
          param: { id: text("id", "Character", "lead"), ...params },
        },
      };
    }
    function toggle(name, on, off) {
      return {
        type: "Select", name, default_val: "true",
        select_list: [{ name: on, val: "true" }, { name: off, val: "false" }],
      };
    }
    add("cl_show", "Show character", "Load a model from data/others and show it.", {
      storage: text("storage", "Model (.clm)", "lan-hero.clm"),
      layer: text("layer", "Layer", "0"),
      x: text("x", "Left (px)", "0"), y: text("y", "Top (px)", "0"),
      width: text("width", "Width (px)", "640"), height: text("height", "Height (px)", "720"),
      zone: text("zone", "Frame body zone", "", false),
      clip: text("clip", "Animation clip or idle*", "", false),
      blink: toggle("Blink", "Automatic", "Off"),
      motion: toggle("Motion responses", "On", "Off"),
      reaction: text("reaction", "Expression on head tap", "", false),
    });
    add("cl_expression", "Set expression", "Leave blank to return to neutral.", {
      expression: text("expression", "Expression", "", false),
      weight: text("weight", "Strength (0–1)", "1"),
      fade: text("fade", "Fade (seconds)", "0.25"),
    });
    add("cl_clip", "Play animation", "Use idle* to cycle idle clips. Leave blank to stop.", {
      clip: text("clip", "Animation clip", "", false),
    });
    add("cl_look", "Look toward", "Aim the eyes and head. Leave blank to face forward.", {
      target: text("target", "pointer, left or right", "", false),
      turn: text("turn", "Head turn multiplier", "1"),
    });
    add("cl_pose", "Pose character", "Set a live input or param. Clear the value to reset it.", {
      kind: {
        type: "Select", name: "Input", default_val: "control",
        select_list: ["control", "expression", "viseme", "param"].map(val => ({ name: val, val })),
      },
      name: text("name", "Name or param ID"),
      value: text("value", "Value", "", false),
    });
    add("cl_talk", "Talking / idle", "Follow the character's voice buffer or the text as it appears.", {
      talking: toggle("Talking", "Talking", "Idle"),
      sebuf: text("sebuf", "Voice buffer (defaults to voconfig)", "", false),
    });
    add("cl_hide", "Hide character", "Hide the character and free its resources.", {});
    return components;
  }
};
