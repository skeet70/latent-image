module Main (main) where

import qualified ArmElf as E
import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (sort)
import Data.Word (Word32)
import Replacement.RootTask.InPlace
import Replacement.RootTask.NandGuards (Change (..))
import System.Environment (getArgs)

check :: String -> Bool -> IO ()
check name ok = unless ok (ioError (userError name))

code :: [Word32] -> B.ByteString
code = B.pack . concatMap (\w -> [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]])

nop, yield, load, ret, self, back1, back2, selfNe, forward :: Word32
nop = 0xe320f000
yield = 0xe320f001
load = 0xe5930000
ret = 0xe12fff1e
self = 0xeafffffe
back1 = 0xeafffffd
back2 = 0xeafffffc
selfNe = 0x1afffffe
forward = 0xea000000

linkSpins :: FilePath -> IO [Word32]
linkSpins path = do
  bytes <- B.readFile path
  elf <- either fail pure (E.parseElf bytes)
  pure (sort (concat [ spins (E.sectionAddress s) (B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) bytes))
    | s <- E.elfSections elf, E.sectionAllocated s, E.sectionExecutable s, E.sectionSize s > 0 ]))

main :: IO ()
main = do
  check "a branch to itself spins" (spins 0x100 (code [ret, self]) == [0x104])
  check "a conditional branch to itself spins" (spins 0 (code [selfNe]) == [0])
  check "loops of hints spin" (spins 0 (code [yield, back1, nop, yield, back2]) == [4, 16])
  check "a loop that loads does not spin" (null (spins 0 (code [load, back1, yield, load, back2])))
  check "a forward branch and one before the code do not spin" (null (spins 0 (code [forward, back2, ret])))

  let stock = code [1, 2, 3, 4]
      owned = code [1, ret, 3, load]
      boot = code [9, 9] <> stock <> code [9]
      place = placeOver [Placed 8 stock owned]
  changes <- either fail pure (place boot)
  check "only differing words change" (changes == [Change 12 2 ret, Change 20 4 load])
  check "the changes give the owned bytes and leave the rest"
    (applyChanges boot changes == code [9, 9] <> owned <> code [9])
  check "a parent that is not stock is refused" (isLeft (place (code [9, 9, 1, 2, 7, 4, 9])))
  check "owned code that spins is refused" (isLeft (placeOver [Placed 8 stock (code [1, 2, 3, self])] boot))

  let service = code [0xe92d4800, 0xe1a0b00d, yield, back1, self, 5, 6, 7]
      stopped = applyChanges service . concat <$> mapM (serviceStops 20 service) (spins 0 service)
  check "both service spins become unit 3 panics at their lines"
    (stopped == Right (code [0xe3a01007, 0xe3a00003, 0xef57544e, back1, 0xeaffffff, 0xe3a010ed, 0xe3a00003, 0xef57544e]))
  check "another spin is refused" (isLeft (serviceStops 20 (code [load, nop, yield, back1]) 12))

  getArgs >>= \units -> case units of
    [numbering, playback, property, record, card] -> do
      placed <- concat <$> mapM linkSpins [numbering, playback, card]
      check ("numbering, playback or the sector read spins: " ++ show placed) (null placed)
      read' <- B.readFile card >>= either fail pure . E.parseElf
      (spans, occupied) <- either fail pure (cardReadPlaced (B.replicate 0x100000 0) read')
      check "the sector read's code lies in its extents and traps fill the rest" (and
        [ B.take 4 (B.drop (fromIntegral (at - placedStart s)) (placedOwned s)) == code [0xe7f0def0]
        | s <- spans, at <- [placedStart s, placedStart s + 4 .. placedStart s + fromIntegral (B.length (placedOwned s)) - 4]
        , not (any (\(low, high) -> low < at + 4 && at < high) occupied) ])
      check "every extent of the sector read holds code" (and
        [any (\(low, _) -> placedStart s == low) occupied | s <- spans])
      settings <- concat <$> mapM linkSpins [property, record]
      check ("the settings links spin elsewhere: " ++ show settings) (settings == settingsSpins)
    _ -> fail "usage: in-place-tests NUMBERING PLAYBACK PROPERTY RECORD_STORE CARD_READ"
