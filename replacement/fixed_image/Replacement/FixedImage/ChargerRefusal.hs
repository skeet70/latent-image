{-# LANGUAGE OverloadedStrings #-}
module Replacement.FixedImage.ChargerRefusal (entry, publications, prove, ChargerCall) where

import qualified ArmElf as E
import Control.Monad (unless)
import Data.Aeson (ToJSON (..), object, (.=))
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Record as R

newtype ChargerCall = ChargerCall Word32

instance ToJSON ChargerCall where
  toJSON (ChargerCall caller) = object ["bl" .= caller, "target" .= entry, "return" .= (caller + 4)]

entry :: Word32
entry = 0x6b5b40

publications :: Either String [R.Publication]
publications = sequence
  [ R.publication entry 0xe92d4830 0xe3a00000
  , R.publication (entry + 4) 0xe28db00c 0xe12fff1e
  ]

prove :: B.ByteString -> Either String [ChargerCall]
prove boot = do
  unless (B.length boot >= fromIntegral (maximum callers + 4)) (Left "charger proof leaves the emitted image")
  unless (map word [entry, entry + 4] == [0xe3a00000, 0xe12fff1e])
    (Left "charger entry is not an unconditional zero return through LR")
  unless (word (entry + 8) == 0xe24dd018) (Left "charger body after the refusal differs from stock")
  traverse call callers
  where
    word = U.word32At boot . fromIntegral
    callers = [0x6b5d08, 0x6b5fc0, 0x6b6008, 0x6b609c, 0x6b6130, 0x6b6230, 0x6b6324, 0x6b642c, 0x6b6544, 0x6b659c]
    call caller = do
      let opcode = word caller
      unless (opcode .&. 0xff000000 == 0xeb000000 && E.directBranchTarget caller opcode == Just entry)
        (Left ("stock charger call does not enter the refusal at " ++ U.showHexWord caller))
      pure (ChargerCall caller)
