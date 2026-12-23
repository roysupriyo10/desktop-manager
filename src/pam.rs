//! Asks the system whether a password is that of the person who runs this, by the same rules as
//! swaylock's.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

const SERVICE: &CStr = c"swaylock";
const SUCCESS: c_int = 0;
const NO_MEMORY: c_int = 5;
const HIDDEN: c_int = 1;
const REFRESH: c_int = 0x10;

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

#[repr(C)]
struct Conversation {
    answer: extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int,
    password: *mut c_void,
}

#[link(name = "pam")]
extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conversation: *const Conversation,
        handle: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_setcred(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(handle: *mut c_void, status: c_int) -> c_int;
}

/// A password, wiped when it is done with. It never grows, so no copy of it is left behind.
pub struct Password(String);

impl Password {
    const ROOM: usize = 512;

    pub fn new() -> Self {
        Self(String::with_capacity(Self::ROOM))
    }

    pub fn push(&mut self, text: &str) {
        for letter in text.chars().filter(|letter| !letter.is_control()) {
            if self.0.len() + letter.len_utf8() < Self::ROOM {
                self.0.push(letter);
            }
        }
    }

    pub fn pop(&mut self) {
        self.0.pop();
    }

    pub fn letters(&self) -> usize {
        self.0.chars().count()
    }
}

impl Default for Password {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        // SAFETY: zeros are valid text, and all of the room is the string's own.
        unsafe {
            let bytes = self.0.as_mut_vec();
            for place in 0..bytes.capacity() {
                ptr::write_volatile(bytes.as_mut_ptr().add(place), 0);
            }
        }
    }
}

/// Gives the password to whatever asks for something hidden, and nothing to the rest.
extern "C" fn answer(
    many: c_int,
    messages: *mut *const Message,
    answers: *mut *mut Response,
    password: *mut c_void,
) -> c_int {
    let many = many.max(0) as usize;
    // SAFETY: PAM hands over `many` messages, and frees the answers itself, with free: that is
    // why they come from calloc and strdup. The password outlives the whole conversation.
    unsafe {
        let list = libc::calloc(many.max(1), size_of::<Response>()).cast::<Response>();
        if list.is_null() {
            return NO_MEMORY;
        }
        for place in 0..many {
            if (**messages.add(place)).style == HIDDEN {
                (*list.add(place)).text = libc::strdup(password.cast::<c_char>());
            }
        }
        *answers = list;
    }
    SUCCESS
}

/// The name of who runs this.
pub fn person() -> Option<String> {
    // SAFETY: the entry is read before anything else could ask for another.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        (!entry.is_null()).then(|| {
            CStr::from_ptr((*entry).pw_name)
                .to_string_lossy()
                .into_owned()
        })
    }
}

/// Whether it is the person's password. A wrong one takes the system about two seconds.
pub fn opens(mut password: Password) -> bool {
    let Some(person) = person().and_then(|person| CString::new(person).ok()) else {
        return false;
    };
    if password.0.contains('\0') {
        return false;
    }
    // There is always room for the end.
    password.0.push('\0');
    let conversation = Conversation {
        answer,
        password: password.0.as_ptr().cast_mut().cast(),
    };
    let mut handle = ptr::null_mut();
    // SAFETY: the names, the conversation and the password live until pam_end.
    unsafe {
        if pam_start(
            SERVICE.as_ptr(),
            person.as_ptr(),
            &conversation,
            &mut handle,
        ) != SUCCESS
        {
            return false;
        }
        let status = pam_authenticate(handle, 0);
        if status == SUCCESS {
            pam_setcred(handle, REFRESH);
        }
        pam_end(handle, status);
        status == SUCCESS
    }
}
