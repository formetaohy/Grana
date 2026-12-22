pub struct Model;

impl Model {
    pub(crate) const NAME: &'static str = "cpsam_v2";
    pub const FILE: &'static str = "cpsam_v2";
    pub(crate) const URL: &'static str =
        "https://huggingface.co/mouseland/cellpose-sam/resolve/main/cpsam_v2";
    pub const LENGTH: u64 = 1_233_586_851;
    pub(crate) const CHECKSUM: &'static str =
        "0f1cc3f7ecdd8a037a57c6c48d9d8921391be4cbce3fa9f13c3e3a2e1253c667";
}

pub(crate) struct Asset {
    pub(crate) url: &'static str,
    pub(crate) length: u64,
    pub(crate) checksum: &'static str,
}

pub(crate) fn asset() -> Asset {
    Asset {
        url: Model::URL,
        length: Model::LENGTH,
        checksum: Model::CHECKSUM,
    }
}
