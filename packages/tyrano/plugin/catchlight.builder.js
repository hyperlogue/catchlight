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
    const toggle = {
      type: "Select", name: "Talking", default_val: "true",
      select_list: [{ name: "Talking", val: "true" }, { name: "Idle", val: "false" }],
    };
    add("cl_show", "Show character", "Load a model from data/others and show it.", {
      storage: text("storage", "Model (.clm)", "lan-hero.clm"),
      layer: text("layer", "Layer", "0"),
      x: text("x", "Left (px)", "0"), y: text("y", "Top (px)", "0"),
      width: text("width", "Width (px)", "640"), height: text("height", "Height (px)", "720"),
      clip: text("clip", "Animation clip", "", false),
    });
    add("cl_expression", "Set expression", "Leave blank to return to neutral.", {
      expression: text("expression", "Expression", "", false),
    });
    add("cl_talk", "Talking / idle", "Animate the mouth during dialogue.", { talking: toggle });
    add("cl_hide", "Hide character", "Hide the character and free its resources.", {});
    return components;
  }
};
