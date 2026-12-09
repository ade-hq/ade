use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::{
    JsonObject,
    common::{Error, ErrorCode, Seq, Uuid7},
    session::{Bye, Hello, Welcome},
};

wire_enum!(RequestTag { Req });
wire_enum!(ResponseTag { Res });
wire_enum!(EventTag { Evt });
wire_enum!(NotificationTag { Ntf });

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub approval_id: Uuid7,
}

/// An open, structurally decoded request. The schema checks operation syntax
/// and argument constraints at their respective dispatch steps.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestEnvelope {
    pub t: RequestTag,
    pub id: u32,
    pub op: String,
    pub args: JsonObject,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
    #[serde(flatten)]
    pub extensions: JsonObject,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationEnvelope {
    pub t: NotificationTag,
    pub op: String,
    pub args: JsonObject,
    #[serde(flatten)]
    pub extensions: JsonObject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResponseStatus<const OK: bool>;

impl<const OK: bool> Serialize for ResponseStatus<OK> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(OK)
    }
}

impl<'de, const OK: bool> Deserialize<'de> for ResponseStatus<OK> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if bool::deserialize(deserializer)? == OK {
            Ok(Self)
        } else {
            Err(de::Error::custom("unexpected response status"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Success<T> {
    pub t: ResponseTag,
    pub id: u32,
    pub ok: ResponseStatus<true>,
    pub ev: Seq,
    pub result: T,
}

impl<T> Success<T> {
    pub fn new(id: u32, ev: Seq, result: T) -> Self {
        Self {
            t: ResponseTag::Res,
            id,
            ok: ResponseStatus,
            ev,
            result,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure<C = String> {
    pub t: ResponseTag,
    pub id: u32,
    pub ok: ResponseStatus<false>,
    pub ev: Seq,
    pub error: Error<C>,
}

impl Failure<ErrorCode> {
    pub fn new(id: u32, ev: Seq, error: Error<ErrorCode>) -> Self {
        Self {
            t: ResponseTag::Res,
            id,
            ok: ResponseStatus,
            ev,
            error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionEnvelope {
    pub t: EventTag,
    pub sub: u32,
    pub ev: Seq,
    pub name: String,
    pub data: JsonObject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeEnvelope {
    pub t: EventTag,
    pub sub: u32,
    pub name: String,
    pub data: JsonObject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamEnvelope {
    pub t: EventTag,
    pub stream: u32,
    pub name: String,
    pub data: JsonObject,
}

/// An open frame shape. Use the base schemas for disjoint event fields and
/// other constraints on data before interpreting a frame.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Frame {
    Hello(Hello),
    Welcome(Box<Welcome>),
    Bye(Bye),
    Request(RequestEnvelope),
    Success(Success<JsonObject>),
    Failure(Failure),
    Subscription(SubscriptionEnvelope),
    Notice(NoticeEnvelope),
    Stream(StreamEnvelope),
    Notification(NotificationEnvelope),
}
