//! Subscribe to a single GPU total. Energy Model also contains component
//! rails and unrelated energy channels that must never be added to it.

use super::*;
use crate::energy::NANOJOULES;

pub(super) type Identifier = unsafe extern "C" fn(Object) -> u64;

#[repr(C)]
struct ArrayCallbacks {
    version: isize,
    retain: Option<unsafe extern "C" fn(Object, Object) -> Object>,
    release: Option<unsafe extern "C" fn(Object, Object)>,
    description: Option<unsafe extern "C" fn(Object) -> Object>,
    equal: Option<unsafe extern "C" fn(Object, Object) -> u8>,
}

unsafe extern "C" {
    static kCFTypeArrayCallBacks: ArrayCallbacks;
    fn CFArrayCreate(
        allocator: Object,
        values: *const Object,
        count: isize,
        callbacks: *const ArrayCallbacks,
    ) -> Object;
    fn CFDictionaryCreateMutableCopy(allocator: Object, capacity: isize, source: Object) -> Object;
    fn CFDictionarySetValue(dictionary: Object, key: Object, value: Object);
}

pub(super) struct EnergyInfo {
    pub unit: Unit,
    pub label: Property,
    pub driver: Identifier,
    pub channel: Identifier,
}

impl EnergyInfo {
    // SAFETY: channel is borrowed from a live IOReport dictionary.
    unsafe fn identity(&self, info: &ChannelInfo, channel: Object) -> Option<[u64; 2]> {
        // SAFETY: All property results are borrowed for the lifetime of the channel.
        unsafe {
            let subgroup = (info.subgroup)(channel);
            if !matches_label((info.group)(channel), "Energy Model")
                || (!subgroup.is_null() && !matches_label(subgroup, ""))
                || !matches_label((info.name)(channel), "GPU Energy")
                || !matches_label((self.label)(channel), "nJ")
                || (self.unit)(channel) != NANOJOULES
            {
                return None;
            }
            Some([(self.driver)(channel), (self.channel)(channel)])
        }
    }

    pub(super) fn matching(
        &self,
        info: &ChannelInfo,
        set: &Owned,
        identity: [u64; 2],
    ) -> Option<Object> {
        let channel = info.single(set)?;
        // SAFETY: single checks the channel type and set keeps it live.
        (unsafe { self.identity(info, channel)? } == identity).then_some(channel)
    }

    pub(super) fn select(
        &self,
        info: &ChannelInfo,
        available: &Owned,
    ) -> Option<(Owned, [u64; 2])> {
        let array = info.array(available)?;
        // SAFETY: The copied dictionary owns the new array. Standard CF
        // callbacks retain the one selected entry after the catalog drops.
        unsafe {
            let count = CFArrayGetCount(array);
            if !(1..=1024).contains(&count) {
                return None;
            }
            let mut selected = None;
            for i in 0..count {
                let candidate = CFArrayGetValueAtIndex(array, i);
                if !is(candidate, CFDictionaryGetTypeID) {
                    return None;
                }
                let name = (info.name)(candidate);
                if !is(name, CFStringGetTypeID) || CFStringGetLength(name) == 0 {
                    return None;
                }
                if matches_label(name, "GPU Energy") && selected.replace(candidate).is_some() {
                    return None;
                }
            }
            let channel = selected?;
            let identity = self.identity(info, channel)?;
            let filtered = CFArrayCreate(ptr::null(), &channel, 1, &kCFTypeArrayCallBacks);
            let filtered = (!filtered.is_null()).then(|| Owned(filtered))?;
            let request = CFDictionaryCreateMutableCopy(ptr::null(), 0, available.0);
            let request = (!request.is_null()).then(|| Owned(request))?;
            CFDictionarySetValue(request.0, info.array_key.0, filtered.0);
            Some((request, identity))
        }
    }
}

pub(super) struct EnergySource {
    pub group: Group,
    pub identity: [u64; 2],
    properties: EnergyInfo,
}

impl EnergySource {
    pub fn open(
        copy: CopyChannels,
        subscribe: Subscribe,
        info: &ChannelInfo,
        properties: EnergyInfo,
    ) -> Option<Self> {
        let name = Owned::string(c"Energy Model")?;
        // SAFETY: Fixed group, no subgroup filter, default options. Copy
        // returns owned metadata only. Never subscribe to the full catalog.
        let catalog = unsafe { copy(name.0, ptr::null(), 0, 0, 0) };
        let catalog = (!catalog.is_null()).then(|| Owned(catalog))?;
        let (request, identity) = properties.select(info, &catalog)?;
        let group = Group::checked(request, subscribe, |set| {
            properties.matching(info, set, identity).is_some()
        })?;
        Some(Self {
            group,
            identity,
            properties,
        })
    }

    pub fn channel(&self, info: &ChannelInfo, sample: &Owned) -> Option<Object> {
        self.properties.matching(info, sample, self.identity)
    }
}
