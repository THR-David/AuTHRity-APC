use anyhow::{anyhow, Result};
use opcua::client::Session;
use opcua::types::{
    AttributeId, DataValue, NodeId, NumericRange, ReadValueId, TimestampsToReturn, Variant,
    WriteValue,
};
use std::time::Duration;

const OPC_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Reads a list of NodeIds in a single network call (Bulk Read).
/// Returns a Vector of f64 values in the same order as the input NodeIds.
pub async fn read_bulk(session: &Session, node_ids: &[NodeId]) -> Result<Vec<f64>> {
    if node_ids.is_empty() {
        return Ok(Vec::new());
    }
    let nodes_to_read: Vec<ReadValueId> = node_ids
        .iter()
        .map(|id| ReadValueId {
            node_id: id.clone(),
            attribute_id: AttributeId::Value as u32,
            index_range: NumericRange::None,
            data_encoding: Default::default(),
        })
        .collect();

    let results = tokio::time::timeout(
        OPC_IO_TIMEOUT,
        session.read(&nodes_to_read, TimestampsToReturn::Both, 0.0),
    )
    .await
    .map_err(|_| anyhow!("OPC UA Read timed out after {}s", OPC_IO_TIMEOUT.as_secs()))?
    .map_err(|e| anyhow!("OPC UA Read Network Error: {}", e))?;

    let mut values = Vec::with_capacity(results.len());
    for (i, val) in results.iter().enumerate() {
        if let Some(ref status) = val.status {
            if status.is_bad() {
                return Err(anyhow!("Bad Status on Node {:?}: {:?}", node_ids[i], status));
            }
        }
        let float_val = match &val.value {
            Some(Variant::Double(v)) => *v,
            Some(Variant::Float(v)) => *v as f64,
            Some(Variant::Int32(v)) => *v as f64,
            Some(Variant::Int64(v)) => *v as f64,
            Some(Variant::UInt32(v)) => *v as f64,
            Some(Variant::Boolean(v)) => if *v { 1.0 } else { 0.0 },
            _ => return Err(anyhow!("Node {:?} is not a number. Got: {:?}", node_ids[i], val.value)),
        };
        values.push(float_val);
    }

    Ok(values)
}

/// Writes a single Double value to a NodeId.
pub async fn write_single(session: &Session, node_id: &NodeId, value: f64) -> Result<()> {
    write_variant(session, node_id, Variant::Double(value)).await
}

/// Writes a single Int32 value to a NodeId (e.g. Mode = 0..3).
pub async fn write_int32(session: &Session, node_id: &NodeId, value: i32) -> Result<()> {
    write_variant(session, node_id, Variant::Int32(value)).await
}

/// Writes a single Boolean value to a NodeId.
pub async fn write_bool(session: &Session, node_id: &NodeId, value: bool) -> Result<()> {
    write_variant(session, node_id, Variant::Boolean(value)).await
}

async fn write_variant(session: &Session, node_id: &NodeId, variant: Variant) -> Result<()> {
    let write_req = WriteValue {
        node_id: node_id.clone(),
        attribute_id: AttributeId::Value as u32,
        index_range: NumericRange::None,
        value: DataValue::new_now(variant),
    };

    let results = tokio::time::timeout(OPC_IO_TIMEOUT, session.write(&[write_req]))
        .await
        .map_err(|_| {
            eprintln!(
                "⚠️ OPC UA write timed out after {}s on {:?}",
                OPC_IO_TIMEOUT.as_secs(),
                node_id
            );
            anyhow!(
                "OPC UA Write timed out after {}s on {:?}",
                OPC_IO_TIMEOUT.as_secs(),
                node_id
            )
        })?
        .map_err(|e| {
            eprintln!("⚠️ OPC UA write network error on {:?}: {}", node_id, e);
            anyhow!("OPC UA Write Network Error: {}", e)
        })?;

    if let Some(code) = results.first() {
        if code.is_bad() {
            eprintln!("⚠️ OPC UA server rejected write to {:?}: {}", node_id, code);
            return Err(anyhow!("Server rejected write to {:?}: {}", node_id, code));
        }
    }
    Ok(())
}
