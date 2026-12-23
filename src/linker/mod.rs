pub mod coff;
pub mod coff_link;
mod helpers;
mod image;
mod implib;
pub mod pdb;
pub mod pe;
pub mod shown;

pub use coff::emit_coff_obj;
pub use coff_link::{
    CoffArchive, CoffArchiveMember, CoffObject, NamedDll, OwnCalls, Pool, Pulled, create_coff_archive, link_coff_objects, link_joined, link_named_coff_objects,
    link_named_coff_objects_as,
};
pub use implib::import_library;
pub use pe::{LinkOptions, LinkReport, Subsystem, link_pe64, link_pe64_with_options};

/// The stack each thread of a program gets unless its project or build asks for another
/// size: the main thread, and every thread `std.sync` starts. Windows only reserves this
/// much address space and backs a page with memory when the stack first grows into it, so
/// a larger figure costs nothing until a thread uses it.
pub const DEFAULT_STACK_BYTES: u64 = 2 << 20;

/// The stack a library or an object file is taken to run on. The program that loads or links
/// it decides its threads' stacks; 1 MiB is what Windows linkers give unless told otherwise.
pub const HOST_STACK_BYTES: u64 = 1 << 20;

/// The stack sizes a program may ask for. Windows reserves address space in steps of 64 KiB,
/// and a frame is reached with 32-bit offsets, so 1 GiB leaves room for the rest.
pub const MIN_STACK_BYTES: u64 = 64 << 10;
pub const MAX_STACK_BYTES: u64 = 1 << 30;

/// Read a stack size written as `512KiB`, `8MiB` or `1GiB`, or as a number of bytes. It must
/// be a whole number of 64 KiB steps from 64 KiB to 1 GiB.
pub fn parse_stack_size(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let (digits, unit) = match t.find(|c: char| !c.is_ascii_digit() && c != '_') {
        Some(at) => (&t[..at], t[at..].trim()),
        None => (t, ""),
    };
    let scale: u64 = match unit {
        "" => 1,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        "KB" | "kB" | "MB" | "GB" | "K" | "M" | "G" => {
            return Err(format!(
                "\"{t}\": write the size in binary units, such as \"{}MiB\": KiB, MiB and GiB are powers of 1024",
                digits.replace('_', "")
            ));
        }
        _ => return Err(format!("\"{t}\" is not a stack size; write it like \"2MiB\", \"512KiB\" or a number of bytes")),
    };
    let n: u64 = digits
        .replace('_', "")
        .parse()
        .map_err(|_| format!("\"{t}\" is not a stack size; write it like \"2MiB\", \"512KiB\" or a number of bytes"))?;
    let bytes = n
        .checked_mul(scale)
        .filter(|b| (MIN_STACK_BYTES..=MAX_STACK_BYTES).contains(b))
        .ok_or_else(|| format!("a stack of \"{t}\" is out of range; it can be from 64KiB to 1GiB"))?;
    if !bytes.is_multiple_of(MIN_STACK_BYTES) {
        return Err(format!("a stack of \"{t}\" is not a whole number of 64KiB steps, which is how Windows reserves it"));
    }
    Ok(bytes)
}

/// `bytes` the way a person reads a stack size: `2 MiB`, `512 KiB`, or plain bytes.
pub fn show_bytes(bytes: u64) -> String {
    if bytes >= 1 << 20 && bytes.is_multiple_of(1 << 20) {
        format!("{} MiB", bytes >> 20)
    } else if bytes >= 1 << 10 && bytes.is_multiple_of(1 << 10) {
        format!("{} KiB", bytes >> 10)
    } else {
        format!("{bytes} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_sizes_are_read_in_binary_units() {
        assert_eq!(parse_stack_size("2MiB"), Ok(2 << 20));
        assert_eq!(parse_stack_size(" 512KiB "), Ok(512 << 10));
        assert_eq!(parse_stack_size("1GiB"), Ok(1 << 30));
        assert_eq!(parse_stack_size("8_388_608"), Ok(8 << 20));
        assert!(parse_stack_size("8MB").unwrap_err().contains("8MiB"));
        assert!(parse_stack_size("32KiB").unwrap_err().contains("64KiB"));
        assert!(parse_stack_size("2GiB").unwrap_err().contains("1GiB"));
        assert!(parse_stack_size("100KiB").unwrap_err().contains("64KiB steps"));
        assert!(parse_stack_size("lots").is_err());
        assert!(parse_stack_size("99999999999999999999GiB").is_err());
        assert_eq!(show_bytes(2 << 20), "2 MiB");
        assert_eq!(show_bytes(192 << 10), "192 KiB");
        assert_eq!(show_bytes(100), "100 bytes");
    }
}
