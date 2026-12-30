module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Replacement.KernelInstall.Wire (Address (..), Core (..), MemoryEvent (..), Source (..), WordValue (..))
import Replacement.RuntimeHelpers.CopyRoutine (ownedCopy, stockCopy)
import Replacement.StartupConsumers.Effects (copyWrites)
import Replacement.StartupConsumers.Source
import System.Exit (exitFailure)

main :: IO ()
main = do
  assert "full task id" (taskId 103 /= Nothing && taskId 0 == Nothing && taskId 121 == Nothing && taskId 0x10067 == Nothing)
  assert "canonical source refusal" (case deriveSource (SourceFiles B.empty B.empty B.empty B.empty) of Left CanonicalSourceRejected -> True; _ -> False)
  let empty = record 0 0 0
  assert "task address is low view" (reserve (input TaskAllocation 7 0x40a10200 empty)
    == allocated 0xa10200 0x40a10204 (record 0xa10200 7 1))
  assert "storage address keeps high view" (reserve (input StorageAllocation 7 0x409c4460 empty)
    == allocated 0x409c4460 0x409c4464 (record 0x409c4460 7 1))
  assert "task capacity equality at the arena boundary" (reserve (input TaskAllocation 4 0x40a5a1fc empty)
    == allocated 0xa5a1fc 0x40a5a200 (record 0xa5a1fc 4 1))
  assert "task capacity refusal above the arena boundary" (reserve (input TaskAllocation 5 0x40a5a1fc empty) == AllocationSizeRejected)
  assert "task capacity refuses the reserved arena" (reserve (input TaskAllocation 4 0x40a5a200 empty) == AllocationSizeRejected)
  assert "task capacity refuses a wrapping cursor" (reserve (input TaskAllocation 4 0xffffffff empty) == AllocationSizeRejected)
  assert "zero task request at the arena boundary keeps the cursor" (reserve (input TaskAllocation 0 0x40a5a200 empty)
    == allocated 0xa5a200 0x40a5a200 (record 0xa5a200 0 1))
  assert "retained task record above the reduced bound refuses" (reserve (input TaskAllocation 16 0x40a10400 (record 0xa5a300 16 0)) == AllocationSizeRejected)
  assert "retained zero record at the arena boundary is admitted" (reserve (input TaskAllocation 0 0x40a10400 (record 0xa5a200 0 0))
    == allocated 0xa5a200 0x40a10400 (record 0xa5a200 0 1))
  assert "retained nonzero record at the arena boundary refuses" (reserve (input TaskAllocation 16 0x40a10400 (record 0xa5a200 16 0)) == AllocationSizeRejected)
  assert "storage capacity refusal" (reserve (input StorageAllocation 5 0x40a0f45c empty) == AllocationSizeRejected)
  assert "reuse does not advance cursor" (reserve (input TaskAllocation 16 0x40a10400 (record 0xa10300 16 0))
    == allocated 0xa10300 0x40a10400 (record 0xa10300 16 1))
  assert "reuse size failure precedes busy" (reserve (input StorageAllocation 12 0x409c4500 (record 0x409c4460 16 1)) == AllocationSizeRejected)
  assert "reserved record refusal" (reserve (input StorageAllocation 16 0x409c4500 (record 0x409c4460 16 1)) == AllocationBusyRejected)
  assert "source unsigned addition wraps" (reserve (input StorageAllocation 0xffffffff 0x409c4461 empty)
    == allocated 0x409c4461 0x409c445d (record 0x409c4461 0xffffffff 1))
  assert "zero requested size keeps cursor" (reserve (input StorageAllocation 0 0x409c4460 empty)
    == allocated 0x409c4460 0x409c4460 (record 0x409c4460 0 1))
  let halfwordsAt halfword byte = replicate 7 (halfword,2) ++ [(byte,1)]
      stockEvents = copyEvents 0x9c4460 0xa10200 (halfwordsAt 0x722130 0x722150)
      ownedEvents = copyEvents 0x9c4460 0xa10200 [(0x7220f4,4),(0x7220fc,4),(0x722104,4),(0x72214c,2),(0x72213c,1)]
      checked routine events = length <$> copyWrites routine 0x9c4460 0xa10200 15 events
      checkedUncached routine loads = length <$> copyWrites routine 0x409c4460 0x40a10200 15 (copyEvents 0x409c4460 0x40a10200 loads)
      frame at = event CpuWrite at 0x40a00000 4
  assert "stock copy is admitted" (checked stockCopy (frame 0x722054:stockEvents) == Just 8)
  assert "owned copy is admitted" (checked ownedCopy (frame 0x722054:ownedEvents) == Just 5)
  assert "both copy the uncached view by halfwords" (checkedUncached stockCopy (halfwordsAt 0x722130 0x722150) == Just 8
    && checkedUncached ownedCopy (halfwordsAt 0x72214c 0x72213c) == Just 8)
  assert "one routine's accesses are refused for the other" (checked stockCopy ownedEvents == Nothing && checked ownedCopy stockEvents == Nothing)
  assert "an undeclared access is refused" (checked ownedCopy (ownedEvents ++ [event CpuWrite 0x722120 0x9c446f 1]) == Nothing)
  assert "a short copy is refused" (checked ownedCopy (take 8 ownedEvents) == Nothing)
  assert "a stored value other than the loaded one is refused"
    (checked ownedCopy (take 9 ownedEvents ++ [stored {eventValue = Just 1} | stored <- drop 9 ownedEvents]) == Nothing)
  where
    assert name condition = unless condition (putStrLn ("FAIL: " ++ name) >> exitFailure)

-- The events of a copy made by loads at these addresses, each stored by the next instruction.
copyEvents :: Word32 -> Word32 -> [(Word32,Word32)] -> [MemoryEvent]
copyEvents destination source loads = concat [[event CpuRead at (source+offset) width,event CpuWrite (at+4) (destination+offset) width]
  | ((at,width),offset) <- zip loads (scanl (+) 0 (map snd loads))]
event :: Source -> Word32 -> Word32 -> Word32 -> MemoryEvent
event source at target width = MemoryEvent
  {eventSource = source,eventAddress = fromIntegral target,eventPhysical = Nothing,eventSize = fromIntegral width,eventValue = Just 0
  ,eventBefore = Nothing,eventByteOrder = Nothing,eventCore = Just Primary,eventPc = Just (Address at),eventInstructions = Nothing,eventTick = Nothing}
record :: Word32 -> Word32 -> Word32 -> Reservation
record base size busy = Reservation (Address base) (ByteCount size) (reservationState (WordValue busy))
input :: AllocationKind -> Word32 -> Word32 -> Reservation -> AllocationInput
input kind bytes cursor = AllocationInput kind (ByteCount bytes) (Address cursor)
allocated :: Word32 -> Word32 -> Reservation -> AllocationResult
allocated pointer cursor = Allocated (Address pointer) (Address cursor)
