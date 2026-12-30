-- | The guarded entries and the last refusal's words.
module Replacement.RootTask.GuardTable
  ( Guard (..)
  , nandGuards
  , backupGuard
  , entryWord
  , lastWord
  ) where

import Data.Word (Word32)

data Guard = Guard
  { guardIndex :: Word32  -- ^ its place in the unit's `ENTRIES`
  , guardName :: String
  , guardEntry :: Word32
  , guardEnd :: Word32
  , guardStock :: Word32  -- ^ the entry's stock word
  , guardRefuser :: Word32
  } deriving (Eq, Show)

nandGuards :: [Guard]
nandGuards =
  [ Guard 0 "write_physical_blocks" 0x6faf5c 0x6fb058 0xe92d4830 0xaef000
  , Guard 1 "erase_physical_blocks" 0x6fb13c 0x6fb1f4 0xe92d4810 0xaef05c
  , Guard 2 "write_mapped_blocks" 0x6fb38c 0x6fb49c 0xe92d49f0 0xaef0b8
  , Guard 3 "erase_mapped_blocks" 0x6fb57c 0x6fb644 0xe92d4870 0xaef114
  , Guard 4 "write_mapped_blocks_default" 0x6fb644 0x6fb710 0xe92d4830 0xaef170
  , Guard 5 "write_mapped_bytes" 0x6fb7c8 0x6fb904 0xe92d4ff0 0xaef1cc
  , Guard 6 "raw_erase" 0x6a9010 0x6a90ac 0xe92d4870 0xaef228
  , Guard 7 "raw_write" 0x6a9268 0x6a9354 0xe92d48f0 0xaef284
  , Guard 8 "trailer_erase" 0x6a9aa4 0x6a9ac4 0xe92d4800 0xaef2e0
  , Guard 9 "firmware_write" 0x6ab4cc 0x6ab750 0xe92d4ff0 0xaef33c
  , Guard 10 "configuration_flush_all" 0x69fea8 0x69fec8 0xe92d4800 0xaef398
  , Guard 11 "configuration_flush" 0x6a9fdc 0x6aa12c 0xe92d49f8 0xaef3f4
  , Guard 12 "write_pages" 0x6efbac 0x6eff70 0xe92d4ff0 0xaef5e0
  , Guard 13 "write_pages_dma" 0x6f0278 0x6f063c 0xe92d4df0 0xaef63c
  , Guard 14 "write_transfer" 0x6f0f6c 0x6f1440 0xe92d4ff0 0xaef698
  , Guard 15 "erase_block" 0x6f0670 0x6f07f4 0xe92d4830 0xaef6f4
  , Guard 16 "erase_repeated" 0x6f0e18 0x6f0f6c 0xe92d4b70 0xaef750 ]

backupGuard :: Guard
backupGuard = Guard 17 "backup_write" 0x6a59b8 0x6a5aac 0xe92d4830 0xaef4ac

-- | The last refusal's words in the journal copier's bank window (`xm1_trace_wire::guard_progress`).
entryWord, lastWord :: Word32
entryWord = 0xb20bf8
lastWord = 0xb20bfc
