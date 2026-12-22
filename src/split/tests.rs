use super::{
    exported_contracts,
    inject_schema,
    minify_json,
    schema_capacity,
    sleb,
    split,
    uleb,
    InjectError,
    Module,
    Reader,
    SplitError,
};

/// A module with the given function exports (`(name, index)`), a memory export, and the given
/// sections appended as `(id, content)`.
fn module(exports: &[(&str, u32)], extra: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut wasm = b"\0asm\x01\0\0\0".to_vec();
    // A custom section, copied as it is.
    wasm.extend([0, 3, 1, b'x', 7]);
    let mut section = uleb(exports.len() as u32 + 1);
    section.extend(uleb(6));
    section.extend(b"memory");
    section.extend([2, 0]);
    for (name, index) in exports {
        section.extend(uleb(name.len() as u32));
        section.extend(name.as_bytes());
        section.push(0);
        section.extend(uleb(*index));
    }
    wasm.push(7);
    wasm.extend(uleb(section.len() as u32));
    wasm.extend(section);
    for (id, content) in extra {
        wasm.push(*id);
        wasm.extend(uleb(content.len() as u32));
        wasm.extend(content);
    }
    wasm
}

fn export_names(wasm: &[u8]) -> Vec<(String, u32)> {
    Module::parse(wasm)
        .unwrap()
        .exports()
        .unwrap()
        .into_iter()
        .map(|export| (export.name, export.index))
        .collect()
}

const COMBINED: &[(&str, u32)] = &[
    ("__odra__my_token::Token__call", 1),
    ("__odra__my_token::Token__transfer", 2),
    ("__odra__odra_modules::Erc20__call", 3),
    ("__odra__odra_modules::Erc20__transfer", 4),
    ("__odra__my_token::Factory__call", 5),
    ("__odra__my_token::Factory__new_contract", 6),
    ("__odra__my_token::Child__call", 7),
    ("__odra__my_token::Child__increment", 8),
    ("__odra__my_token::Child__init", 9),
];

#[test]
fn split_keeps_the_contracts_exports_under_their_plain_names() {
    let combined = module(COMBINED, &[]);
    let token = split(&combined, "my_token::Token", None).unwrap();
    assert_eq!(
        export_names(&token),
        [
            ("memory".to_string(), 0),
            ("call".to_string(), 1),
            ("transfer".to_string(), 2)
        ]
    );
    // Everything but the export section is copied as it is.
    assert_eq!(&token[..13], &combined[..13]);

    let erc20 = split(&combined, "odra_modules::Erc20", None).unwrap();
    assert_eq!(
        export_names(&erc20),
        [
            ("memory".to_string(), 0),
            ("call".to_string(), 3),
            ("transfer".to_string(), 4)
        ]
    );
}

#[test]
fn split_of_a_factory_keeps_its_childs_exports_but_its_call() {
    let combined = module(COMBINED, &[]);
    let factory = split(&combined, "my_token::Factory", Some("my_token::Child")).unwrap();
    assert_eq!(
        export_names(&factory),
        [
            ("memory".to_string(), 0),
            ("call".to_string(), 5),
            ("new_contract".to_string(), 6),
            ("increment".to_string(), 8),
            ("init".to_string(), 9)
        ]
    );
    // The child's exports must not shadow the factory's.
    let clashing = module(
        &[
            ("__odra__c::Factory__call", 1),
            ("__odra__c::Factory__init", 2),
            ("__odra__c::Child__init", 3),
        ],
        &[],
    );
    assert_eq!(
        split(&clashing, "c::Factory", Some("c::Child")),
        Err(SplitError::ChildExportClash("init".to_string()))
    );
}

#[test]
fn split_fails_for_a_contract_the_wasm_does_not_export() {
    let combined = module(COMBINED, &[]);
    assert_eq!(
        split(&combined, "my_token::Missing", None),
        Err(SplitError::NoExports)
    );
    // `Token` is not `Tok`: the prefix ends with the `__` after the struct.
    assert_eq!(
        split(&combined, "my_token::Tok", None),
        Err(SplitError::NoExports)
    );
    // A wasm built per contract has no prefixed exports at all.
    let plain = module(&[("call", 1)], &[]);
    assert_eq!(
        split(&plain, "my_token::Token", None),
        Err(SplitError::NoExports)
    );
    assert!(matches!(
        split(b"not wasm", "my_token::Token", None),
        Err(SplitError::Unreadable(_))
    ));
}

#[test]
fn lists_the_contracts_a_combined_wasm_exports() {
    let contracts = exported_contracts(&module(COMBINED, &[])).unwrap();
    assert_eq!(
        contracts.into_iter().collect::<Vec<_>>(),
        [
            "my_token::Child",
            "my_token::Factory",
            "my_token::Token",
            "odra_modules::Erc20"
        ]
    );
    assert!(exported_contracts(&module(&[("call", 1)], &[]))
        .unwrap()
        .is_empty());
}

/// A data section with a segment of `prefix` bytes then the slot (buffer at `buffer`, capacity
/// `capacity`), at address 1024, after a passive segment.
fn data_section(version: u32, buffer: u32, capacity: u32) -> Vec<u8> {
    let mut slot = b"ODRA_SCHEMA_SLOT".to_vec();
    for field in [version, buffer, capacity, 0] {
        slot.extend(field.to_le_bytes());
    }
    let mut bytes = b"some data".to_vec();
    bytes.extend(slot);
    let mut section = uleb(2);
    // A passive segment.
    section.extend([1, 2, b'p', b'q']);
    section.extend([0, 0x41]);
    section.extend(sleb(1024));
    section.push(0x0b);
    section.extend(uleb(bytes.len() as u32));
    section.extend(bytes);
    section
}

/// The data segments of a module as `(address, bytes)`, passive ones without an address.
fn segments(wasm: &[u8]) -> Vec<(Option<u32>, Vec<u8>)> {
    let module = Module::parse(wasm).unwrap();
    let mut reader = Reader(module.section(11).unwrap());
    let count = reader.u32().unwrap();
    (0..count)
        .map(|_| {
            let (offset, bytes) = reader.data_segment().unwrap();
            (offset, bytes.to_vec())
        })
        .collect()
}

#[test]
fn injects_the_schema_into_the_buffer_and_its_length_into_the_slot() {
    let wasm = module(&[("call", 1)], &[(11, data_section(1, 70000, 4096))]);
    let injected = inject_schema(&wasm, b"{\"a\":1}").unwrap();
    let segments = segments(&injected);
    assert_eq!(segments.len(), 4);
    assert_eq!(segments[..2], self::segments(&wasm)[..]);
    assert_eq!(segments[2], (Some(70000), b"{\"a\":1}".to_vec()));
    // The slot starts 9 bytes into the segment at 1024; the length is at byte 28 of it.
    assert_eq!(
        segments[3],
        (Some(1024 + 9 + 28), 7u32.to_le_bytes().to_vec())
    );
    // The other sections are untouched.
    assert_eq!(export_names(&injected), export_names(&wasm));
}

#[test]
fn injection_updates_a_data_count_section() {
    let wasm = module(
        &[("call", 1)],
        &[(12, uleb(2)), (11, data_section(1, 70000, 4096))],
    );
    let injected = inject_schema(&wasm, b"{}").unwrap();
    assert_eq!(
        Module::parse(&injected).unwrap().section(12).unwrap(),
        &uleb(4)[..]
    );
}

#[test]
fn injection_refuses_what_it_cannot_write() {
    let wasm = module(&[("call", 1)], &[(11, data_section(1, 70000, 4))]);
    assert_eq!(
        inject_schema(&wasm, b"12345"),
        Err(InjectError::TooLarge(5, 4))
    );
    assert!(inject_schema(&wasm, b"1234").is_ok());

    let other_version = module(&[("call", 1)], &[(11, data_section(2, 70000, 4096))]);
    assert_eq!(
        inject_schema(&other_version, b"{}"),
        Err(InjectError::SlotVersion(2))
    );

    // A wasm built without the split cfg has no slot.
    let mut no_slot = uleb(1);
    no_slot.extend([0, 0x41, 0, 0x0b, 2, b'h', b'i']);
    assert_eq!(
        inject_schema(&module(&[("call", 1)], &[(11, no_slot)]), b"{}"),
        Err(InjectError::NoSlot)
    );
    assert_eq!(
        inject_schema(&module(&[("call", 1)], &[]), b"{}"),
        Err(InjectError::NoSlot)
    );
}

#[test]
fn minifies_json_outside_strings_only() {
    let pretty = "{\n  \"name\": \"Erc 20\",\n  \"list\": [\n    1,\n    \"a \\\" b\"\n  ]\n}\n";
    assert_eq!(
        minify_json(pretty),
        "{\"name\":\"Erc 20\",\"list\":[1,\"a \\\" b\"]}"
    );
}

#[test]
fn capacity_is_the_largest_schema_rounded_up_to_4_kib() {
    assert_eq!(schema_capacity(0), 0);
    assert_eq!(schema_capacity(1), 4096);
    assert_eq!(schema_capacity(4096), 4096);
    assert_eq!(schema_capacity(12_083), 12_288);
    assert_eq!(schema_capacity(15_812), 16_384);
}

#[test]
fn leb128_round_trips() {
    for value in [
        0i32,
        1,
        63,
        64,
        -1,
        -64,
        -65,
        1024,
        1_119_792,
        i32::MAX,
        i32::MIN,
    ] {
        assert_eq!(Reader(&sleb(value as i64)).i32().unwrap(), value);
    }
    for value in [0u32, 127, 128, 70000, u32::MAX] {
        assert_eq!(Reader(&uleb(value)).u32().unwrap(), value);
    }
}
