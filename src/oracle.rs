//! Authentication for paired portfolio feeds. Authorities are fixed at market creation.
use super::*;
use ed25519_dalek::{Signature, VerifyingKey};

#[derive(Clone, Copy, Debug)]
pub struct Reader {
    pub key: [u8; 32],
    /// Stable provider identity assigned by the market operator.
    pub source: [u8; 32],
}

#[derive(Clone, Copy, Debug)]
pub struct Reports {
    pub primary: Snapshot,
    pub witness: Snapshot,
    pub slot: u64,
    pub signatures: [[u8; 64]; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct Oracle {
    pub market: [u8; 32],
    pub readers: [Reader; 2],
    pub max_age_ms: u64,
}

impl Oracle {
    pub(crate) fn validate(&self) -> Result<()> {
        let [a, b] = self.readers;
        if self.market == [0; 32]
            || self.max_age_ms == 0
            || a.key == b.key
            || a.source == b.source
            || self.readers.iter().any(|r| {
                r.source == [0; 32]
                    || VerifyingKey::from_bytes(&r.key).map_or(true, |k| k.is_weak())
            })
        {
            return Err(Error::InvalidReader);
        }
        Ok(())
    }
}

/// Domain, market, source, slot, three clocks, paired values and full trade state.
/// All integer fields use little-endian encoding.
pub fn report_message(
    market: [u8; 32],
    source: [u8; 32],
    slot: u64,
    s: Snapshot,
) -> Result<[u8; 169]> {
    let Feed::Paired { price, average } = s.feed else {
        return Err(Error::InvalidMarket);
    };
    let mut bytes = [0; 169];
    bytes[..16].copy_from_slice(b"QP-RISK-PRICE-v1");
    bytes[16..48].copy_from_slice(&market);
    bytes[48..80].copy_from_slice(&source);
    bytes[80] = s.trade.dir as u8;
    for (dest, field) in bytes[81..].chunks_exact_mut(8).zip([
        slot,
        s.observed_ms,
        s.posted_ms,
        s.state_ms,
        price,
        average,
        s.trade.size,
        s.trade.avg_entry,
        s.trade.margin,
        s.trade.cash as u64,
        s.trade.units,
    ]) {
        dest.copy_from_slice(&field.to_le_bytes());
    }
    Ok(bytes)
}

impl Reports {
    pub(crate) fn verify(self, oracle: Oracle, now_ms: u64) -> Result<Observation> {
        for ((reader, snapshot), signature) in oracle
            .readers
            .into_iter()
            .zip([self.primary, self.witness])
            .zip(self.signatures)
        {
            let message = report_message(oracle.market, reader.source, self.slot, snapshot)?;
            VerifyingKey::from_bytes(&reader.key)
                .map_err(|_| Error::InvalidReader)?
                .verify_strict(&message, &Signature::from_bytes(&signature))
                .map_err(|_| Error::InvalidSignature)?;
        }
        let obs = Observation {
            primary: self.primary,
            witness: self.witness,
            slot: self.slot,
            now_ms,
            max_age_ms: oracle.max_age_ms,
        };
        obs.matching_marks(Side::Long)?;
        Ok(obs)
    }
}
