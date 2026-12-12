"""Strict v3 output shapes used by the direct measurement owner.

The shared headless_contract.json corpus is checked against these shapes and
Rust Command::validate_output. User examples using the server retain its codec.
"""


def object_fields(value, names):
    return isinstance(value, dict) and set(value) == set(names.split())


def integer(value, bits=64):
    return type(value) is int and 0 <= value < (1 << bits)


def optional_string(value):
    return value is None or isinstance(value, str)


def reflected(value):
    return (object_fields(value, "status value") and value["status"] == "readable"
            or object_fields(value, "status reason") and value["status"] == "unavailable"
            and isinstance(value["reason"], str)
            and value["reason"] in {"missing", "not_registered", "not_reflectable", "not_serializable"})


def handle(value):
    return object_fields(value, "index generation") and all(integer(value[key], 32) for key in value)


def metadata(value):
    return (object_fields(value, "name type_path") and isinstance(value["name"], str)
            and optional_string(value["type_path"]))


def node(value):
    return (object_fields(value, "entity name children") and handle(value["entity"])
            and optional_string(value["name"]) and isinstance(value["children"], list)
            and all(node(child) for child in value["children"]))


def inspected(item):
    if object_fields(item, "kind result") and item["kind"] == "resource":
        result = item["result"]
        return (object_fields(result, "kind type_path") and result["kind"] == "metadata"
                and isinstance(result["type_path"], str)
                or object_fields(result, "kind type_path value") and result["kind"] == "value"
                and isinstance(result["type_path"], str) and reflected(result["value"]))
    if not object_fields(item, "kind entity result") or item["kind"] != "entity" or not handle(item["entity"]):
        return False
    result = item["result"]
    if object_fields(result, "kind name component_count"):
        return result["kind"] == "summary" and optional_string(result["name"]) and integer(result["component_count"], 32)
    if object_fields(result, "kind components") and isinstance(result["components"], list):
        if result["kind"] == "component_names":
            return all(metadata(value) for value in result["components"])
        if result["kind"] == "components":
            return all(object_fields(value, "component value") and metadata(value["component"])
                       and reflected(value["value"]) for value in result["components"])
    return object_fields(result, "kind root") and result["kind"] == "hierarchy" and node(result["root"])


def valid_output(command, arguments, output):
    if command in {"shutdown", "input.text.input", "input.keyboard.press", "input.keyboard.release",
                   "input.pointer.move_to", "input.pointer.move_by", "input.pointer.press",
                   "input.pointer.release", "input.pointer.scroll"}:
        return output is None
    if command == "tick.warp.start":
        return (isinstance(arguments, dict) and object_fields(output, "requested_ticks executed_ticks outcome")
                and integer(output["requested_ticks"]) and integer(output["executed_ticks"])
                and output["requested_ticks"] == arguments.get("ticks")
                and output["executed_ticks"] <= output["requested_ticks"]
                and output["outcome"] in ("completed", "stopped")
                and (output["outcome"] == "stopped" or output["executed_ticks"] == output["requested_ticks"]))
    if command == "tick.warp.stop":
        return object_fields(output, "was_running") and type(output["was_running"]) is bool
    if command == "tick.warp.set_pace":
        if not object_fields(output, "pace"):
            return False
        pace = output["pace"]
        # serde's existing internally tagged unit variant accepts extra fields
        # despite deny_unknown_fields. Preserve that v3 behavior, not a new migration.
        return (isinstance(pace, dict) and pace.get("kind") == "as_fast_as_possible"
                or object_fields(pace, "kind target") and pace["kind"] == "ticks_per_second"
                and type(pace["target"]) in (int, float))
    if command == "inspect.query":
        return object_fields(output, "items") and isinstance(output["items"], list) and all(inspected(item) for item in output["items"])
    if command == "screenshot.capture":
        return (isinstance(arguments, dict) and object_fields(output, "path width height overwritten")
                and isinstance(output["path"], str) and output["path"] == arguments.get("path")
                and integer(output["width"], 32) and output["width"] > 0
                and integer(output["height"], 32) and output["height"] > 0
                and type(output["overwritten"]) is bool)
    # This is the measurement command subset, not a second general SDK client.
    # An unknown command may be rejected by the app, never completed permissively.
    return False
