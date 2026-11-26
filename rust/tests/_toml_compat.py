"""Minimal TOML parser for Python <3.11 (stub compatible with tomllib)."""
import re

def loads(text: str) -> dict:
    processed = _preprocess(text)
    result: dict = {}
    current_section: list[str] = []
    current_array: list[dict] | None = None
    current_array_item: dict | None = None
    
    for line in processed.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith('#'):
            continue
        
        # Section header [foo.bar]
        section_match = re.match(r'^\[([^\]]+)\]$', stripped)
        if section_match:
            keys = [k.strip() for k in section_match.group(1).split('.')]
            current_section = keys
            current_array = None
            current_array_item = None
            d = result
            for k in keys:
                if k not in d:
                    d[k] = {}
                d = d[k]
            continue
        
        # Array of tables [[foo.bar]]
        array_table_match = re.match(r'^\[\[([^\]]+)\]\]$', stripped)
        if array_table_match:
            keys = [k.strip() for k in array_table_match.group(1).split('.')]
            d = result
            for k in keys[:-1]:
                if k not in d:
                    d[k] = {}
                d = d[k]
            target_key = keys[-1]
            if target_key not in d:
                d[target_key] = []
            new_item: dict = {}
            d[target_key].append(new_item)
            current_section = keys
            current_array = d[target_key]
            current_array_item = new_item
            continue
        
        # Key = value
        if '=' in stripped:
            key_part, val_part = stripped.split('=', 1)
            val_part = val_part.strip()
            keys = [k.strip().strip('"') for k in key_part.strip().split('.')]
            value = _parse_value(val_part)
            
            if current_array_item is not None:
                # Inside array-of-tables: put directly in current array item
                d = current_array_item
            else:
                d = result
                for k in current_section:
                    d = d[k]
            
            target = keys[-1]
            for k in keys[:-1]:
                if k not in d:
                    d[k] = {}
                d = d[k]
            d[target] = value
    
    return result

def _preprocess(text: str) -> str:
    """Join multi-line arrays into single lines."""
    lines = text.splitlines()
    processed = []
    i = 0
    while i < len(lines):
        line = lines[i]
        stripped = line.strip()
        eq_idx = stripped.find('=')
        if eq_idx >= 0:
            value_part = stripped[eq_idx+1:].strip()
            if value_part.startswith('[') and ']' not in value_part:
                parts = [stripped]
                i += 1
                while i < len(lines):
                    next_line = lines[i].strip()
                    parts.append(next_line)
                    if ']' in next_line:
                        break
                    i += 1
                joined = ' '.join(parts)
                processed.append(joined)
                continue
        processed.append(line)
        i += 1
    return '\n'.join(processed)

def _parse_value(s: str):
    s = s.strip()
    if s.startswith('"'):
        end = s.index('"', 1)
        return s[1:end]
    if s in ('true', 'false'):
        return s == 'true'
    if s.startswith('['):
        inner = s[1:].rstrip(']').strip()
        if not inner:
            return []
        items = [i.strip() for i in inner.split(',')]
        return [_parse_value(i) for i in items if i]
    try:
        return int(s)
    except ValueError:
        pass
    try:
        return float(s)
    except ValueError:
        pass
    return s
