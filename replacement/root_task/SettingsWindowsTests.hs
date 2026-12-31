module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.Word (Word8)
import Replacement.RootTask.ReadRam (Window (..))
import Replacement.RootTask.SettingsWindows

check :: String -> Bool -> IO ()
check name ok = unless ok (ioError (userError name))

-- | A pass of zeros with bytes set at (window, offset).
pass :: [(Int, Int, Word8)] -> [B.ByteString]
pass set = [B.pack [value w at | at <- [0 .. windowBytes window - 1]] | (w, window) <- zip [0 ..] comparedWindows]
  where value w at = case [v | (w', at', v) <- set, w' == w, at' == at] of
          v : _ -> v
          [] -> 0

main :: IO ()
main = do
  let clock value = (0, 9, value)
      setting = (0, 100, 0x31)
      stock = [[pass [clock 1, setting], pass [clock 2, setting]], [pass [clock 1, setting]]]
  check "owned settings equal to stock pass, whatever a moving byte holds" (compareSettings stock [pass [clock 7, setting]] == Right (1, []))
  check "a changed setting is reported at its address with both values"
    (compareSettings stock [pass [clock 1, setting], pass [clock 1]] == Right (1, [Difference 0x0096ccc8 0x31 0]))
  check "a changed header byte is reported" (compareSettings stock [pass [clock 1, setting, (2, 11, 4)]] == Right (1, [Difference 0x409c2827 0 4]))
  check "the bank's last byte is compared" (compareSettings stock [pass [clock 1, setting, (1, 201, 9)]] == Right (1, [Difference 0x0096ce25 0 9]))
  check "one stock boot gives no mask" (isLeft (compareSettings (take 1 stock) [pass []]))
  check "a pass without a window is refused" (isLeft (compareSettings stock [B.empty : drop 1 (pass [])]))
  check "an owned boot without a pass is refused" (isLeft (compareSettings stock []))
