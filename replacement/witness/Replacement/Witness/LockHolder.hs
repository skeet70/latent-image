-- | Who holds a lock word: K9's acquire stores its return address, so a word held on core 0 names the call site.
module Replacement.Witness.LockHolder
  ( LockHolder (..)
  , lockHolder
  , holderText
  , unitAt
  ) where

import Data.List (find)
import Data.Word (Word32)
import Numeric (showHex)

data LockHolder
  = Free
  | -- | Stock's 1, which only domain B's acquire stores once K9 is in.
    Core1
  | -- | The return address of the acquire's call on core 0.
    Core0At Word32
  deriving (Eq, Show)

lockHolder :: Word32 -> LockHolder
lockHolder value = case value of
  0 -> Free
  1 -> Core1
  _ -> Core0At value

holderText :: LockHolder -> String
holderText holder = case holder of
  Free -> "free"
  Core1 -> "core 1"
  Core0At site -> "core 0 at 0x" ++ showHex site "" ++ maybe " in no owned or loader code" (" in " ++) (unitAt site)

-- | The unit whose code reservation holds an address: loader A, or a bank of KD1's and KD2's layout (kd1-layout.md).
unitAt :: Word32 -> Maybe String
unitAt address = snd <$> find (\((start, end), _) -> start <= address && address < end) units

units :: [((Word32, Word32), String)]
units =
  [ ((0x40000, 0x4db00), "loader A")
  , ((0xb10c00, 0xb19000), "K2 queues")
  , ((0xb19000, 0xb1b000), "K3 semaphores")
  , ((0xb1b000, 0xb1f000), "K4 flags")
  , ((0xb1f000, 0xb20000), "K5 helpers")
  , ((0xb21000, 0xb23000), "K7b lifecycle")
  , ((0xb23000, 0xb24000), "K7c task records")
  , ((0xb24000, 0xb25000), "K8 cyclic")
  , ((0xb25000, 0xb26000), "witness bank 1")
  , ((0xb26000, 0xb26800), "K9 scheduler")
  , ((0xb26800, 0xb27000), "the switch-off path's tick")
  , ((0xb27000, 0xb27800), "K10 dispatcher")
  , ((0xb27800, 0xb28000), "the switch-off path")
  , ((0xb28000, 0xb2a000), "witness bank 2")
  ]
