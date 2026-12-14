import { expect, test } from "bun:test";

test("Builder exposes all scenario commands and writes text inputs to their own parameters", () => {
  const writes: unknown[] = [];
  const Plugin = require("../plugin/catchlight.builder.js");
  const plugin = new Plugin({
    component: {
      changeParam(component: unknown, name: string, value: string) {
        writes.push([component, name, value]);
      },
    },
  });
  const components = plugin.defineComponents();
  expect(Object.keys(components).sort()).toEqual([
    "cl_clip", "cl_expression", "cl_hide", "cl_look", "cl_pose", "cl_show", "cl_talk",
  ]);
  for (const name of Object.keys(components)) {
    const { param } = components[name].component;
    expect(param.id.default_val).toBe("lead");
    for (const key of Object.keys(param)) {
      if (param[key].type === "Text") {
        param[key].onChange("custom", name);
        expect(writes.pop()).toEqual([name, key, "custom"]);
      }
    }
  }
});
