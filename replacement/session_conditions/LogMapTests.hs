{-# LANGUAGE OverloadedStrings #-}

-- | LogMapTests PLAN CHECKER: synthetic block maps through the binary. Their used and free blocks follow the shape of
-- the XM1-body-01 maps captured 2026-10-08 (0 to 68 used) and 2026-10-25 (50 free, 70 up free); which logical block
-- holds which is made up.
module Main (main) where

import Control.Monad (unless)
import qualified Data.Aeson as Aeson
import qualified Data.ByteString as B
import Data.Bits (setBit, shiftR)
import Data.IORef (modifyIORef', newIORef, readIORef)
import Data.List (isInfixOf, (\\))
import Data.Word (Word16, Word32)
import System.Directory (createDirectoryIfMissing, getTemporaryDirectory, removePathForcibly)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>))
import System.Posix.Process (getProcessID)
import System.Process (readProcessWithExitCode)

-- | A map with the log's blocks (logical 0x5a to 0x5d) and the free blocks given; the rest hold other logical blocks.
blockMap :: [Maybe Word16] -> [Word16] -> B.ByteString
blockMap logs free = header [0x380, 0x80, 0x6c] <> half 68 <> half 0 <> B.concat (map half entries) <> bitmap
  where
    others = [0 .. 0x7f] \\ (free ++ [physical | Just physical <- logs])
    entries = take 0x5a (others ++ repeat 0xffff) ++ map (maybe 0xffff id) logs ++ take 14 (drop 0x5a others ++ repeat 0xffff)
    bitmap = B.pack [foldl setBit 0 [fromIntegral (physical - 8 * byte) | physical <- free, physical `div` 8 == byte] | byte <- [0 .. 15]]

header :: [Word32] -> B.ByteString
header values = B.pack [fromIntegral (value `shiftR` s) | value <- values, s <- [0, 8, 16, 24]]

half :: Word16 -> B.ByteString
half value = B.pack [fromIntegral value, fromIntegral (value `shiftR` 8)]

main :: IO ()
main = do
  [planPath, binary] <- getArgs
  failures <- newIORef (0 :: Int)
  tmp <- getTemporaryDirectory
  pid <- getProcessID
  let root = tmp </> ("log-map-tests-" ++ show pid)
      check name ok = unless ok (putStrLn ("FAIL " ++ name) >> modifyIORef' failures (+ 1))
      write name bytes = do
        createDirectoryIfMissing True (root </> name </> "ram")
        B.writeFile (root </> name </> "ram" </> "000-0095dae0.bin") bytes
      run arguments = readProcessWithExitCode binary ("log-map" : arguments) ""
      compared name before after code text = do
        write "before" before >> write "after" after
        (exit, out, _) <- run ["compare", root </> "before", root </> "after"]
        check name (exit == code && text `isInfixOf` last ("" : lines out))
      refused name before after text = do
        write "before" before >> write "after" after
        (exit, out, err) <- run ["compare", root </> "before", root </> "after"]
        check name (exit == ExitFailure 1 && null out && text `isInfixOf` err)
      none = replicate 4 Nothing
      october8 = blockMap none [69 .. 127]
      october25 = blockMap none (50 : [70 .. 127])
      written = map Just [71, 72, 69, 70]
      no = ExitSuccess
      changed = ExitFailure 1

  createDirectoryIfMissing True root
  _ <- run ["plan", root </> "plan.json"]
  committed <- Aeson.decodeStrict <$> B.readFile planPath
  produced <- Aeson.decodeStrict <$> B.readFile (root </> "plan.json")
  check "the committed plan is the one `log-map plan` writes" (committed == (produced :: Maybe Aeson.Value) && committed /= Nothing)

  -- Each row of the comparison.
  compared "empty, still empty" october8 october8 no "operation log: no completed write"
  compared "empty, still empty, though other blocks moved" october8 october25 no "operation log: no completed write"
  compared "empty, then written" october8 (blockMap written [73 .. 127]) changed "operation log: written"
  compared "empty, then one block written" october8 (blockMap [Nothing, Nothing, Just 69, Nothing] [70 .. 127]) changed "operation log: written"
  compared "mapped, then moved" (blockMap (map Just [10, 11, 12, 13]) [69 .. 127]) (blockMap (map Just [12, 13, 10, 11]) [69 .. 127]) changed "operation log: erased or written"
  compared "mapped, then empty" (blockMap written [73 .. 127]) october8 changed "operation log: erased or written"
  compared "mapped, unchanged, a write would move it" (blockMap (map Just [71, 72, 69, 70]) (50 : [73 .. 127])) (blockMap (map Just [71, 72, 69, 70]) (50 : [73 .. 127])) no "operation log: no completed write"
  compared "mapped where a write would land again" (blockMap written [73 .. 127]) (blockMap written [73 .. 127]) changed "operation log: cannot tell"
  compared "mapped, unchanged, other blocks moved" (blockMap written (50 : [73 .. 127])) (blockMap written (50 : [74 .. 127])) changed "operation log: cannot tell"

  -- Readings that decide nothing.
  let badHeader = header [0x380, 0x80, 0x6d] <> B.drop 12 october8
  refused "a bad header before" badHeader october8 "header"
  refused "a bad header after" october8 badHeader "header"
  refused "a short read" october8 (B.take 247 october8) "247 of 248"
  refused "a used block listed as free" october8 (blockMap none [69 .. 127] `withLog` 69) "lists a used block as free"
  write "before" october8
  (same, _, _) <- run ["compare", root </> "before", root </> "." </> "before"]
  check "one capture compared with itself is refused" (same == ExitFailure 1)

  write "shown" october25
  (code, shown, _) <- run ["show", root </> "shown"]
  check "show prints the log blocks, the free count and the landing blocks" (code == ExitSuccess && all (`isInfixOf` shown)
    ["0x5a unmapped, 0x5b unmapped, 0x5c unmapped, 0x5d unmapped", "free blocks: 59", "0x5a 0x3c7, 0x5b 0x3c8, 0x5c 0x3b2, 0x5d 0x3c6"])
  B.writeFile (root </> "shown" </> "ram" </> "001-0095dae0.bin") october25
  (twice, _, _) <- run ["show", root </> "shown"]
  check "two captures in one directory are refused" (twice == ExitFailure 1)
  removePathForcibly root

  count <- readIORef failures
  if count == 0 then putStrLn "log-map tests: ok" else exitFailure
  where
    withLog bytes physical = B.take 0xc4 bytes <> half physical <> B.drop 0xc6 bytes
