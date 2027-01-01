module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.Word (Word32)
import Replacement.FileService.Cold
import Replacement.RootTask.InPlace (applyChanges)
import Replacement.RootTask.JournalPlace

check :: String -> Bool -> IO ()
check name ok = unless ok (ioError (userError name))

code :: [Word32] -> B.ByteString
code = B.pack . concatMap (\w -> [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]])

-- | The image: two entries at 0 and 4, a word at 8 for the second spin's panic, the service from 0x20, and the area's
-- code from 0x60 and 0x70.
image :: [Word32] -> [Word32] -> [Word32] -> B.ByteString
image front body areaCode = B.concat [padded 0x20 front, padded 0x40 body, padded 0x20 areaCode]
  where padded size held = B.take size (code held <> B.replicate size 0)

service :: JournalPlace -> [Word32] -> [[Word32]] -> (Word32, Word32) -> ColdFileService
service place body areaCode (first, second) = ColdFileService
  { coldBody = Span 0x20 (code body), coldAreaCode = zipWith Span [0x60, 0x70] (map code areaCode), coldRetired = []
  , coldEntries = [Entry "media_task" 0 first, Entry "read" 4 second], coldBoundaries = [], coldFileReceipt = Nothing
  , coldJournalProbe = Just (JournalProbePlacement 0 0 0 JournalStartupProbe (Just place)) }

oldService, newService :: ColdFileService
oldService = service (InFile 0x30) [11, 12, 13, 14, 0x31504a53, 0, 0, 0, 15, 16] [] (0x20, 0x28)
newService = service (InFileAndArea 0x34) [11, 21, 0xeafffffe, 23, 24, 0x31504a53, 0, 0, 0, 25] [[31, 32], [33]] (0x20, 0x24)

entry, checkFirst :: Word32
entry = 0xea000007 -- at 4, to 0x28
checkFirst = 0xea000099

parent :: Word32 -> B.ByteString
parent first = image [first, entry] [11, 12, 13, 14, 0x31504a53, 77, 78, 79, 15, 16] []

main :: IO ()
main = do
  let direct = 0xea000006
      move viaCheck old new boot = copyJournal 8 viaCheck old new boot
      never = const False
      copied boot = applyChanges boot <$> move (== 0) oldService newService boot
      -- The spin branches to the panic at 8, which holds line 237.
      after first = image [first, 0xea000006, 0xe3a010ed, 0xe3a00003, 0xef57544e] [11, 21, 0xeafffff6, 23, 24, 0x31504a53, 77, 78, 79, 25] [31, 32, 0, 0, 33]
  check "body, entries, stop and the copy's code change, and the card's layout moves along" (copied (parent direct) == Right (after direct))
  check "an entry through the start-up check stays" (copied (parent checkFirst) == Right (after checkFirst))
  check "a foreign entry is refused" (isLeft (move never oldService newService (parent checkFirst)))
  check "a parent without the old link is refused" (isLeft (copied (image [direct, entry] [11, 99] [])))
  check "a parent whose journal is copied already is refused" (isLeft (move never newService newService (after direct)))
  check "a link that keeps the file's journal is refused" (isLeft (move never oldService oldService (parent direct)))
  let retiring at word s = s { coldRetired = [Span 0 (code [entry]), Span at (code [word])] }
  check "links that differ outside their bodies and entries are refused, and an entry's own word may differ"
    (isLeft (move never (retiring 12 1 oldService) (retiring 12 2 newService) (parent direct))
      && isLeft (move never (retiring 12 1 oldService) (retiring 16 1 newService) (parent direct))
      && move never (retiring 12 1 oldService) (retiring 12 1 newService) (parent direct) == move never oldService newService (parent direct)
      && move never (retiring 4 1 oldService) (retiring 4 2 newService) (parent direct) == move never oldService newService (parent direct))
  check "a place that is not free is refused" (isLeft (copied (image [direct, entry] [11, 12, 13, 14, 0x31504a53, 77, 78, 79, 15, 16] [5])))
  check "the image holds the service it was given" (holdsService (parent direct) oldService && not (holdsService (parent direct) newService))
  let handler = [0xe92d4800, 0xe1a0b00d, 0xe320f001, 0xeafffffd]
      stopped = [0xe3a01007, 0xe3a00003, 0xef57544e, 0xeafffffd]
      linked first middle last' area' = service (InFileAndArea 0x38) ([first] ++ middle ++ [0x31504a53, 0, 0, 0, last']) area' (0x20, 0x48)
      bound = linked 11 (stopped ++ [0xeafffff3]) 25 [[31, 32], [33]]
      raw = linked 12 (handler ++ [0xeafffffe]) 26 [[31, 34], [33]]
      panics = [0xe3a010ed, 0xe3a00003, 0xef57544e]
      holding thunk' first second last' area' = image ([direct, 0xea00000f] ++ thunk') ([first] ++ stopped ++ [second, 0x31504a53, 77, 78, 79, last']) area'
      held = holding panics 11 0xeafffff3 25 [31, 32, 0, 0, 33]
      update old new boot = updateService 8 never old new boot
  check "an update keeps both stops" ((applyChanges held <$> update bound raw held) == Right (holding panics 12 0xeafffff3 26 [31, 34, 0, 0, 33]))
  check "a changed word in the parent's body is refused" (isLeft (update bound raw (holding panics 11 0xeafffff3 99 [31, 32, 0, 0, 33])))
  check "another word where the handle table's panic lies is refused" (isLeft (update bound raw (holding [0xe3a010ed, 0xe3a00003, 5] 11 0xeafffff3 25 [31, 32, 0, 0, 33])))
  check "a link without one of the spins, or with another one, is refused"
    (all (\new -> isLeft (update bound new held))
      [linked 12 (handler ++ [5]) 26 [[31, 34], [33]], linked 12 ([1, 2, 3, 4] ++ [0xeafffffe]) 26 [[31, 34], [33]], linked 12 (handler ++ [0xeafffffe]) 0xeafffffe [[31, 34], [33]]])
  check "a spin in the code of the journal's copy is refused" (isLeft (update bound (linked 12 (handler ++ [0xeafffffe]) 26 [[31, 34], [0xeafffffe]]) held))
  check "only a raw link over a bound one loses stops" (losesStops bound raw && not (losesStops raw raw) && not (losesStops bound bound))
  putStrLn "journal-place tests passed"
